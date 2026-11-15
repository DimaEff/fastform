#include <metal_stdlib>
using namespace metal;

// Вершина приходит как float4: xy — позиция в NDC, z — phase вдоль штриха.
// Геометрию строит Rust (spike/ws/api): шейдер только трансформирует.

struct VOut {
    float4 position [[position]];
    float phase;
};

vertex VOut ff_vs(uint vid [[vertex_id]], const device float4 *verts [[buffer(0)]]) {
    VOut out;
    float4 v = verts[vid];
    out.position = float4(v.xy, 0.0, 1.0);
    out.phase = v.z;
    return out;
}

fragment float4 ff_fs(VOut in [[stage_in]]) {
    float a = 0.78 + 0.22 * in.phase;
    return float4(0.92 * a, 0.92 * a, 0.98, 1.0);
}
