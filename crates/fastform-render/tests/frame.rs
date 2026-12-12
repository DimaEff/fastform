//! Frame assembly: traversal order, batches and the reuse contract.

mod support;

use fastform_math::Rect;
use fastform_render::{FRAME_BATCHES, FRAME_INDICES, FRAME_VERTICES, Frame, FrameFull, build};
use support::{CHILD_A, CHILD_B, PARENT, TestDoc, TestMeshes, oid, vertex_words, x_of};

fn frame() -> Frame {
    Frame::with_capacity(FRAME_VERTICES, FRAME_INDICES, FRAME_BATCHES)
}

#[test]
fn frame_is_byte_identical_for_the_same_document() {
    let doc = TestDoc::nested();
    let meshes = TestMeshes::for_doc(&doc);
    let visible = doc.visible();
    let mut first = frame();
    let mut second = frame();
    build(&mut first, &doc, &meshes, &visible).unwrap();
    build(&mut second, &doc, &meshes, &visible).unwrap();

    assert_eq!(
        vertex_words(&first.vertices),
        vertex_words(&second.vertices)
    );
    assert_eq!(first.indices, second.indices);
    assert_eq!(first.batches, second.batches);
    assert_eq!(first.bounds, second.bounds);
}

#[test]
fn equal_pipelines_merge_into_one_batch_in_tree_order() {
    let doc = TestDoc::reversed_siblings();
    let meshes = TestMeshes::for_doc(&doc);
    let visible = doc.visible();
    assert_eq!(visible, vec![oid(PARENT), oid(CHILD_A), oid(CHILD_B)]);

    let mut frame = frame();
    build(&mut frame, &doc, &meshes, &visible).unwrap();

    assert_eq!(frame.batches.len(), 1);
    assert_eq!(frame.batches[0].z, 0);
    assert_eq!(frame.batches[0].index_count, 18);
    assert_eq!(frame.vertices[0].pos[0].to_bits(), x_of(CHILD_B).to_bits());
}

#[test]
fn invisible_objects_are_skipped_but_their_descendants_are_visited() {
    let doc = TestDoc::nested();
    let meshes = TestMeshes::for_doc(&doc);
    let visible = vec![oid(CHILD_B)];

    let mut frame = frame();
    build(&mut frame, &doc, &meshes, &visible).unwrap();

    assert_eq!(frame.batches.len(), 1);
    assert_eq!(frame.batches[0].index_count, 6);
    assert_eq!(frame.vertices.len(), 4);
    assert_eq!(frame.vertices[0].pos[0].to_bits(), x_of(CHILD_B).to_bits());
}

#[test]
fn empty_document_produces_an_empty_frame() {
    let doc = TestDoc::new(&[]);
    let meshes = TestMeshes::for_ids(&[]);
    let mut frame = frame();

    build(&mut frame, &doc, &meshes, &[]).unwrap();

    assert_eq!(frame.vertices.len(), 0);
    assert_eq!(frame.indices.len(), 0);
    assert_eq!(frame.batches.len(), 0);
    assert_eq!(frame.bounds, Rect::new(0.0, 0.0, 0.0, 0.0));
}

#[test]
fn frame_full_is_returned_instead_of_growing() {
    let doc = TestDoc::nested();
    let meshes = TestMeshes::for_doc(&doc);
    let visible = doc.visible();
    let mut frame = Frame::with_capacity(2, FRAME_INDICES, FRAME_BATCHES);

    assert_eq!(build(&mut frame, &doc, &meshes, &visible), Err(FrameFull));
    assert_eq!(frame.vertices.len(), 0);
}

#[test]
fn batch_full_is_returned_instead_of_growing() {
    let doc = TestDoc::nested();
    let meshes = TestMeshes::for_doc(&doc);
    let visible = doc.visible();
    let mut frame = Frame::with_capacity(FRAME_VERTICES, FRAME_INDICES, 0);

    assert_eq!(build(&mut frame, &doc, &meshes, &visible), Err(FrameFull));
}

#[test]
fn frame_bounds_cover_every_vertex() {
    let doc = TestDoc::nested();
    let meshes = TestMeshes::for_doc(&doc);
    let visible = doc.visible();
    let mut frame = frame();

    build(&mut frame, &doc, &meshes, &visible).unwrap();

    assert_eq!(frame.bounds, Rect::new(x_of(PARENT), 0.0, 21.0, 1.0));
}
