// C ABI спайка. Написан руками, обязан совпадать с spike/ws/ffi/src/lib.rs.
// Расхождение layout ловится тестом `layout_matches_header` в ffi-крейте.
#ifndef FASTFORM_SPIKE_H
#define FASTFORM_SPIKE_H

#include <stddef.h>
#include <stdint.h>

typedef struct {
    float x;
    float y;
    float pressure;
    float phase;
    double t;
} FFSample;

typedef struct {
    float x;
    float y;
    float phase;
    float alpha;
} FFVertex;

uint32_t ff_api_version(void);

// Сколько вершин нужно на `count` сэмплов (2 на сэмпл).
size_t ff_vertex_capacity(size_t count);

// Полоса вдоль готовых сэмплов. Возвращает число записанных вершин или 0,
// если буфера не хватило (частичная запись запрещена).
size_t ff_stroke_vertices(const FFSample *samples, size_t count, float width,
                          FFVertex *out, size_t cap);

// Фиксированный жест R1: одинаковый на любом устройстве.
size_t ff_demo_vertices(size_t n, float width, FFVertex *out, size_t cap);

// R5: второй путь геометрии — wasm-модуль из бандла под wasmi.
// ff_wasm_init возвращает 1 при успехе, 0 при ошибке (текст — ff_wasm_last_error).
uint32_t ff_wasm_init(const uint8_t *bytes, size_t len);
const uint8_t *ff_wasm_last_error(void);
size_t ff_wasm_max_samples(void);
size_t ff_wasm_stroke(const FFSample *samples, size_t count, float width,
                      FFVertex *out, size_t cap);

#endif /* FASTFORM_SPIKE_H */
