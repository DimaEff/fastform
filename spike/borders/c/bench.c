// R12: драйвер на C для границы C ABI.
//
// Линкуется с двумя Rust-статиблиблиотеками: продуктовой `libfastform_spike.a`
// (`ff_stroke_vertices`) и стендовой `libborders_touch.a` (`ff_touch` — пустой вызов,
// принимающий указатели). Для каждой функции через границу меряется пара: сама функция
// и такая же функция, но обычный вызов C→C (`local_touch` из `empty.c`, отдельная
// единица трансляции, чтобы clang её не встроил).
//
// Формат — CSV без шапки: `граница,вид,путь,N,p50_мкс,p95_мкс,p99_мкс`.

#include <math.h>
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <time.h>

// Продуктовый заголовок: layout сэмпла и вершины берётся оттуда, а не переписывается.
#include "fastform_spike.h"

// Стендовый «пустой» вызов (spike/borders/touch/src/lib.rs). В продуктовый ABI не входит.
size_t ff_touch(const FFSample *samples, size_t count, FFVertex *out, size_t cap);

// Тот же «пустой» вызов, но обычная функция C в соседней единице трансляции.
size_t local_touch(const FFSample *samples, size_t count, FFVertex *out, size_t cap);

#define BATCH 1000
#define WARMUP 200
#define N 2000
#define PACK 1000
#define WIDTH 0.06f

static volatile size_t sink;

static uint64_t now_ns(void) {
    struct timespec ts;
    if (clock_gettime(CLOCK_MONOTONIC_RAW, &ts) != 0) {
        perror("clock_gettime");
        exit(1);
    }
    return (uint64_t)ts.tv_sec * 1000000000ull + (uint64_t)ts.tv_nsec;
}

static int cmp_f64(const void *a, const void *b) {
    double x = *(const double *)a, y = *(const double *)b;
    return (x > y) - (x < y);
}

static double percentile(double *values, size_t n, double p) {
    if (n == 0) return 0.0 / 0.0;
    qsort(values, n, sizeof(double), cmp_f64);
    // То же правило, что в Rust-бенче: ceil(n·p) − 1.
    size_t index = (size_t)ceil((double)n * p);
    index = index == 0 ? 0 : index - 1;
    if (index >= n) index = n - 1;
    return values[index];
}

static void report(const char *kind, const char *path, double *values, size_t n) {
    printf("C ABI,%s,%s,%zu,%.4f,%.4f,%.4f\n", kind, path, n,
           percentile(values, n, 0.50), percentile(values, n, 0.95), percentile(values, n, 0.99));
}

// --- входные данные: та же формула, что в borders/baseline/src/main.rs --------------------------

static FFSample *make_samples(void) {
    FFSample *s = malloc(sizeof(FFSample) * BATCH);
    if (!s) {
        fprintf(stderr, "нет памяти\n");
        exit(1);
    }
    for (size_t i = 0; i < BATCH; i++) {
        float f = (float)i;
        s[i].x = 0.1f + f * 0.0008f;
        s[i].y = (float)((i * 37) % 1000) * 0.001f;
        s[i].pressure = 0.5f;
        s[i].phase = f / 999.0f;
        s[i].t = (double)i * 0.001;
    }
    return s;
}

int main(void) {
    FFSample *samples = make_samples();
    FFVertex *out = malloc(sizeof(FFVertex) * BATCH * 2);
    if (!out) {
        fprintf(stderr, "нет памяти\n");
        exit(1);
    }

    // 1. Пакеты по PACK вызовов на один замер. Одиночный замер (таймер вокруг одного вызова)
    //    на этой машине даёт p50 = 0: разрешение CLOCK_MONOTONIC_RAW — 42 нс, а вызов короче.
    //    Поэтому цена перехода меряется пакетом: цена таймера делится на PACK.
    for (int i = 0; i < WARMUP; i++) {
        for (int k = 0; k < PACK; k++) sink = ff_touch(samples, BATCH, out, BATCH * 2);
        for (int k = 0; k < PACK; k++) sink = local_touch(samples, BATCH, out, BATCH * 2);
    }
    double *pack_boundary = malloc(sizeof(double) * N);
    double *pack_local = malloc(sizeof(double) * N);
    if (!pack_boundary || !pack_local) {
        fprintf(stderr, "нет памяти\n");
        exit(1);
    }
    for (int i = 0; i < N; i++) {
        uint64_t t0 = now_ns();
        for (int k = 0; k < PACK; k++) sink = ff_touch(samples, BATCH, out, BATCH * 2);
        uint64_t t1 = now_ns();
        pack_boundary[i] = (double)(t1 - t0) / 1000.0 / PACK;

        t0 = now_ns();
        for (int k = 0; k < PACK; k++) sink = local_touch(samples, BATCH, out, BATCH * 2);
        t1 = now_ns();
        pack_local[i] = (double)(t1 - t0) / 1000.0 / PACK;
    }
    // Контроль: тот же цикл без вызова вообще. Если он стоит столько же, сколько вызов,
    // значит компилятор вызов выбросил, и мерить нечего.
    double *pack_empty = malloc(sizeof(double) * N);
    if (!pack_empty) {
        fprintf(stderr, "нет памяти\n");
        exit(1);
    }
    for (int i = 0; i < WARMUP; i++) {
        for (int k = 0; k < PACK; k++) sink = (size_t)k;
    }
    for (int i = 0; i < N; i++) {
        uint64_t t0 = now_ns();
        for (int k = 0; k < PACK; k++) sink = (size_t)k;
        uint64_t t1 = now_ns();
        pack_empty[i] = (double)(t1 - t0) / 1000.0 / PACK;
    }

    report("ff_touch (пакет 1000)", "через границу", pack_boundary, N);
    report("local_touch (пакет 1000)", "базовая линия", pack_local, N);
    report("цикл без вызова (пакет 1000)", "базовая линия", pack_empty, N);

    // 2. Полный вызов через границу: геометрия видна, граница — нет.
    for (int i = 0; i < WARMUP; i++) sink = ff_stroke_vertices(samples, BATCH, WIDTH, out, BATCH * 2);
    double *full = malloc(sizeof(double) * N);
    if (!full) {
        fprintf(stderr, "нет памяти\n");
        exit(1);
    }
    for (int i = 0; i < N; i++) {
        uint64_t t0 = now_ns();
        size_t written = ff_stroke_vertices(samples, BATCH, WIDTH, out, BATCH * 2);
        uint64_t t1 = now_ns();
        if (written == 0) {
            fprintf(stderr, "ff_stroke_vertices вернул 0\n");
            return 1;
        }
        full[i] = (double)(t1 - t0) / 1000.0;
    }
    report("ff_stroke_vertices", "через границу", full, N);

    if (sink == 0) fprintf(stderr, "sink не обновлялся\n");
    return 0;
}
