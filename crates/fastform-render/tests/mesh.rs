//! `MeshBuilder`: bounded copies out of a host-owned geometry buffer.

mod support;

use fastform_api::{GeometryBuf, Vertex};
use fastform_math::Rect;
use fastform_render::{MeshBuilder, MeshFull};
use support::vertex;

/// Appends `source` and `indices` to a freshly wrapped buffer.
fn fill(buffer: &mut GeometryBuf<'_>, source: &[Vertex], indices: &[u32]) {
    for &value in source {
        buffer
            .push_vertex(value)
            .expect("the storage is sized for it");
    }
    for &value in indices {
        buffer
            .push_index(value)
            .expect("the storage is sized for it");
    }
}

#[test]
fn mesh_builder_reports_mesh_full_instead_of_growing() {
    let mut builder = MeshBuilder::with_capacity(1, 0);
    let mut vertices = [vertex(0.0, 0.0), vertex(1.0, 0.0)];
    let mut indices: [u32; 0] = [];
    let first = vertices[0];
    let second = vertices[1];
    let mut geometry = GeometryBuf::new(&mut vertices, &mut indices);
    geometry.push_vertex(first).unwrap();
    geometry.push_vertex(second).unwrap();
    assert_eq!(builder.append_geometry(&geometry), Err(MeshFull));
}

#[test]
fn mesh_builder_offsets_indices_by_the_existing_vertex_count() {
    let mut builder = MeshBuilder::with_capacity(6, 6);
    let source = [vertex(0.0, 0.0), vertex(1.0, 0.0), vertex(0.0, 1.0)];

    let mut vertices = [vertex(0.0, 0.0); 3];
    let mut indices = [0_u32; 3];
    let mut geometry = GeometryBuf::new(&mut vertices, &mut indices);
    fill(&mut geometry, &source, &[0, 1, 2]);
    builder.append_geometry(&geometry).unwrap();

    let mut vertices = [vertex(0.0, 0.0); 3];
    let mut indices = [0_u32; 3];
    let mut geometry = GeometryBuf::new(&mut vertices, &mut indices);
    fill(&mut geometry, &source, &[0, 1, 2]);
    builder.append_geometry(&geometry).unwrap();

    assert_eq!(builder.mesh().indices, vec![0, 1, 2, 3, 4, 5]);
    assert_eq!(builder.mesh().vertices.len(), 6);
}

#[test]
fn mesh_builder_bounds_cover_the_appended_vertices() {
    let mut builder = MeshBuilder::with_capacity(4, 0);
    let source = [
        vertex(2.0, -1.0),
        vertex(3.0, -1.0),
        vertex(2.0, 4.0),
        vertex(3.0, 4.0),
    ];
    let mut vertices = [vertex(0.0, 0.0); 4];
    let mut indices: [u32; 0] = [];
    let mut geometry = GeometryBuf::new(&mut vertices, &mut indices);
    fill(&mut geometry, &source, &[]);
    builder.append_geometry(&geometry).unwrap();

    assert_eq!(builder.mesh().bounds, Rect::new(2.0, -1.0, 1.0, 5.0));
}

#[test]
fn mesh_builder_keeps_the_written_prefix_on_overflow() {
    let mut builder = MeshBuilder::with_capacity(3, 6);
    let source = [
        vertex(0.0, 0.0),
        vertex(1.0, 0.0),
        vertex(0.0, 1.0),
        vertex(1.0, 1.0),
    ];
    let mut vertices = [vertex(0.0, 0.0); 4];
    let mut indices = [0_u32; 6];
    let mut geometry = GeometryBuf::new(&mut vertices, &mut indices);
    fill(&mut geometry, &source, &[0, 1, 2, 2, 1, 3]);

    assert_eq!(builder.append_geometry(&geometry), Err(MeshFull));
    assert_eq!(builder.mesh().vertices.len(), 3);
    assert_eq!(builder.mesh().indices.len(), 0);
    assert_eq!(builder.mesh().bounds, Rect::new(0.0, 0.0, 1.0, 1.0));
}

#[test]
fn mesh_builder_clear_resets_geometry_and_keeps_capacity() {
    let mut builder = MeshBuilder::with_capacity(4, 6);
    let source = [vertex(0.0, 0.0), vertex(1.0, 0.0), vertex(0.0, 1.0)];
    let mut vertices = [vertex(0.0, 0.0); 3];
    let mut indices = [0_u32; 3];
    let mut geometry = GeometryBuf::new(&mut vertices, &mut indices);
    fill(&mut geometry, &source, &[0, 1, 2]);
    builder.append_geometry(&geometry).unwrap();

    builder.clear();

    assert_eq!(builder.mesh().vertices.len(), 0);
    assert_eq!(builder.mesh().indices.len(), 0);
    assert_eq!(builder.mesh().bounds, Rect::new(0.0, 0.0, 0.0, 0.0));
    assert!(builder.mesh().vertices.capacity() >= 4);
}

#[test]
fn mesh_builder_accepts_empty_geometry() {
    let mut builder = MeshBuilder::with_capacity(0, 0);
    let mut vertices = [];
    let mut indices = [];
    let geometry = GeometryBuf::new(&mut vertices, &mut indices);

    assert_eq!(builder.append_geometry(&geometry), Ok(()));
    assert_eq!(builder.mesh().vertices.len(), 0);
    assert_eq!(builder.mesh().indices.len(), 0);
}
