// R12: «пустой» вызов, но уже не через границу Rust, а обычная функция C.
//
// Отдельная единица трансляции без LTO: clang не может её встроить в `bench.c`, поэтому
// `local_touch` — настоящий вызов. Разница `ff_touch − local_touch` и есть цена того, что
// вторая функция написана на Rust и линкуется из статиблиблиотеки.

#include <stddef.h>

#include "fastform_spike.h"

size_t local_touch(const FFSample *samples, size_t count, FFVertex *out, size_t cap) {
    if (!samples || !out) {
        return 0;
    }
    return count < cap ? count : cap;
}
