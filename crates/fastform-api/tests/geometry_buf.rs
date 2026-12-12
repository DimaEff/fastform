//! Host access to the bounded vertex and index buffer used by brushes.
//!
//! The renderer copies the written prefix into a mesh, so the host needs a
//! read-only view of what a plugin actually appended. The whole backing slice
//! stays private: a caller cannot read uninitialised capacity.

use fastform_api::{GeometryBuf, Vertex};

fn vertex(x: f32, y: f32) -> Vertex {
    Vertex {
        pos: [x, y],
        width: 1.0,
        uv: [0.0, 0.0],
        color: 0x1122_3344,
    }
}

#[test]
fn geometry_buf_exposes_only_the_written_prefix() {
    let mut vertices = [vertex(0.0, 0.0); 4];
    let mut indices = [0_u32; 6];
    let mut buffer = GeometryBuf::new(&mut vertices, &mut indices);

    buffer.push_vertex(vertex(1.0, 2.0)).unwrap();
    buffer.push_vertex(vertex(3.0, 4.0)).unwrap();
    buffer.push_index(0).unwrap();
    buffer.push_index(1).unwrap();
    buffer.push_index(0).unwrap();

    assert_eq!(buffer.used(), 2);
    assert_eq!(buffer.capacity(), 4);
    assert_eq!(buffer.vertices(), &[vertex(1.0, 2.0), vertex(3.0, 4.0)]);
    assert_eq!(buffer.indices(), &[0, 1, 0]);
}

#[test]
fn geometry_buf_clear_keeps_the_capacity() {
    let mut vertices = [vertex(0.0, 0.0); 2];
    let mut indices = [0_u32; 3];
    let mut buffer = GeometryBuf::new(&mut vertices, &mut indices);
    buffer.push_vertex(vertex(1.0, 1.0)).unwrap();
    buffer.push_index(0).unwrap();

    buffer.clear();

    assert_eq!(buffer.used(), 0);
    assert_eq!(buffer.capacity(), 2);
    assert_eq!(buffer.vertices(), []);
    assert_eq!(buffer.indices(), []);
    buffer.push_vertex(vertex(5.0, 6.0)).unwrap();
    assert_eq!(buffer.vertices(), &[vertex(5.0, 6.0)]);
}
