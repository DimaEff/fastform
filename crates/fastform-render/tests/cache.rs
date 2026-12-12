//! `MeshCache`: key-driven invalidation and deterministic LRU eviction.

mod support;

use std::cell::Cell;

use fastform_api::{GeometryBuf, Vertex};
use fastform_render::{MeshBuilder, MeshCache, MeshKey, StyleKey};
use support::{oid, vertex};

const ID: u64 = 2;

fn style(size: f32, color: u32, opacity: f32) -> StyleKey {
    StyleKey {
        size_bits: size.to_bits(),
        color,
        opacity_bits: opacity.to_bits(),
    }
}

fn key(sample_count: u32) -> MeshKey {
    MeshKey {
        transform: [1.0_f32.to_bits(), 0, 0, 0, 1.0_f32.to_bits(), 0],
        style: style(2.0, 0x11, 1.0),
        sample_count,
        extra_hash: 0,
    }
}

/// Appends `count` vertices on a horizontal line.
fn append_line(builder: &mut MeshBuilder, count: usize) {
    let source: Vec<Vertex> = (0..count)
        .map(|index| vertex(f32::from(u16::try_from(index).expect("small fixture")), 0.0))
        .collect();
    let mut vertices = vec![vertex(0.0, 0.0); count];
    let mut indices: [u32; 0] = [];
    let mut geometry = GeometryBuf::new(&mut vertices, &mut indices);
    for &value in &source {
        geometry.push_vertex(value).expect("the storage is sized");
    }
    builder
        .append_geometry(&geometry)
        .expect("the builder is sized");
}

#[test]
fn mesh_cache_reuses_a_matching_key() {
    let mut cache = MeshCache::new(64 * 1024 * 1024);
    let build_count = Cell::new(0);

    let first = cache
        .get_or_build(oid(ID), key(2), |builder| {
            build_count.set(build_count.get() + 1);
            append_line(builder, 2);
        })
        .clone();
    let second = cache
        .get_or_build(oid(ID), key(2), |builder| {
            build_count.set(build_count.get() + 1);
            append_line(builder, 2);
        })
        .clone();

    assert_eq!(build_count.get(), 1);
    assert_eq!(first, second);
    assert_eq!(cache.len(), 1);
}

#[test]
fn mesh_cache_rebuilds_when_the_key_changes() {
    let mut cache = MeshCache::new(64 * 1024 * 1024);
    let build_count = Cell::new(0);

    let first = cache
        .get_or_build(oid(ID), key(2), |builder| {
            build_count.set(build_count.get() + 1);
            append_line(builder, 2);
        })
        .clone();
    let second = cache
        .get_or_build(oid(ID), key(3), |builder| {
            build_count.set(build_count.get() + 1);
            append_line(builder, 3);
        })
        .clone();

    assert_eq!(first.vertices.len(), 2);
    assert_eq!(second.vertices.len(), 3);
    assert_eq!(build_count.get(), 2);
    // One entry per object: the new key replaces the old mesh instead of
    // keeping two copies under the same `ObjId`.
    assert_eq!(cache.len(), 1);
}

#[test]
fn mesh_cache_rebuilds_on_transform_style_and_extra_changes() {
    let base = key(2);
    let identity = base.transform;
    let changed = [
        MeshKey {
            sample_count: 3,
            ..base
        },
        MeshKey {
            transform: [2.0_f32.to_bits(), 0, 0, 0, 1.0_f32.to_bits(), 0],
            ..base
        },
        MeshKey {
            transform: identity,
            style: style(3.0, 0x11, 1.0),
            ..base
        },
        MeshKey {
            style: style(2.0, 0x22, 1.0),
            ..base
        },
        MeshKey {
            style: style(2.0, 0x11, 0.5),
            ..base
        },
        MeshKey {
            extra_hash: 7,
            ..base
        },
    ];

    for (index, next) in changed.iter().enumerate() {
        let mut cache = MeshCache::new(64 * 1024 * 1024);
        let build_count = Cell::new(0);
        let _ = cache.get_or_build(oid(ID), base, |builder| {
            build_count.set(build_count.get() + 1);
            append_line(builder, 1);
        });
        let _ = cache.get_or_build(oid(ID), *next, |builder| {
            build_count.set(build_count.get() + 1);
            append_line(builder, 1);
        });
        assert_eq!(build_count.get(), 2, "key variant {index} must rebuild");
        assert_eq!(cache.len(), 1, "key variant {index}");
    }
}

#[test]
fn mesh_cache_evicts_the_least_recently_used_entry() {
    let a = oid(2);
    let b = oid(3);
    let c = oid(4);
    // One single-vertex mesh is 24 bytes, so two entries fit in 48 exactly.
    let mut cache = MeshCache::new(48);
    let _ = cache.get_or_build(a, key(1), |builder| append_line(builder, 1));
    let _ = cache.get_or_build(b, key(2), |builder| append_line(builder, 1));
    let _ = cache.get_or_build(a, key(1), |_| panic!("`a` is still cached"));
    let _ = cache.get_or_build(c, key(3), |builder| append_line(builder, 1));

    assert_eq!(cache.len(), 2);
    let build_count = Cell::new(0);
    let _ = cache.get_or_build(a, key(1), |builder| {
        build_count.set(build_count.get() + 1);
        append_line(builder, 1);
    });
    let _ = cache.get_or_build(c, key(3), |builder| {
        build_count.set(build_count.get() + 1);
        append_line(builder, 1);
    });
    assert_eq!(
        build_count.get(),
        0,
        "`a` and `c` survived, `b` was evicted"
    );
    let _ = cache.get_or_build(b, key(2), |builder| {
        build_count.set(build_count.get() + 1);
        append_line(builder, 1);
    });
    assert_eq!(build_count.get(), 1, "`b` must be rebuilt after eviction");
}

#[test]
fn mesh_cache_keeps_a_single_entry_that_exceeds_the_budget() {
    let mut cache = MeshCache::new(1);
    let mesh = cache
        .get_or_build(oid(ID), key(1), |builder| append_line(builder, 1))
        .clone();

    assert_eq!(mesh.vertices.len(), 1);
    assert_eq!(cache.len(), 1);
}

#[test]
fn empty_cache_reports_empty() {
    let cache = MeshCache::new(64 * 1024 * 1024);
    assert_eq!(cache.len(), 0);
    let empty = cache.is_empty();
    assert!(empty);
}
