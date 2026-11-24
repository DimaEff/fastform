#include <metal_stdlib>
using namespace metal;

// Вершина приходит как float4: xy — позиция в NDC, z — phase вдоль штриха.
// Геометрию строит Rust (spike/ws/api): шейдер только трансформирует.
//
// R10: камера — `cam.xy` (масштаб), `cam.zw` (сдвиг в NDC). В остальных прогонах передаётся
// единичная камера (1, 1, 0, 0): путь вершин не меняется.

struct VOut {
    float4 position [[position]];
    float phase;
};

vertex VOut ff_vs(uint vid [[vertex_id]], const device float4 *verts [[buffer(0)]],
                  constant float4 &cam [[buffer(1)]]) {
    VOut out;
    float4 v = verts[vid];
    out.position = float4(v.xy * cam.xy + cam.zw, 0.0, 1.0);
    out.phase = v.z;
    return out;
}

// R6: цвет чернил — форма, а не константа. Для камеры нужен цвет, которого нет ни у белого пера,
// ни у серого рельса: бирюзовый. В обычных прогонах передаётся прежний цвет (0.92, 0.92, 0.98).
fragment float4 ff_fs(VOut in [[stage_in]], constant float4 &tint [[buffer(0)]]) {
    float a = 0.78 + 0.22 * in.phase;
    return float4(tint.r * a, tint.g * a, tint.b * a, 1.0);
}
