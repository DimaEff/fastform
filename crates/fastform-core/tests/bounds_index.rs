//! The `BoundsIndex` contract: deterministic STR, lazy rebuild, exact query
//! results (`design/46 §1.4`).

mod support;

use fastform_api::{DocView, FieldPatch, ObjId, Op, Rect};
use fastform_core::Document;
use proptest::prelude::*;

use support::{Driver, SplitMix64, group_object, key_for, query_oracle, rect_aabb};

fn rect(x: f32, y: f32, w: f32, h: f32) -> Rect {
    Rect::new(x, y, w, h)
}

fn random_rect(rng: &mut SplitMix64) -> Rect {
    let x = rng.coord();
    let y = rng.coord();
    Rect::new(x, y, rng.size(), rng.size())
}

#[test]
fn an_empty_document_has_no_hits() {
    support::watchdog();
    let mut doc = support::document();
    assert_eq!(doc.query(rect(-1.0, -1.0, 2.0, 2.0)), Vec::<ObjId>::new());
}

#[test]
fn query_returns_live_objects_sorted_by_id() {
    support::watchdog();
    let mut doc = support::document();
    let mut driver = Driver::remote();
    let ids: Vec<ObjId> = (0..5).map(|_| driver.id()).collect();
    let ops: Vec<Op> = ids
        .iter()
        .enumerate()
        .map(|(index, id)| Op::Add {
            object: group_object(
                *id,
                ObjId::ROOT,
                &key_for(u64::try_from(index).expect("fits")),
                support::identity(),
                rect(0.0, 0.0, 10.0, 10.0),
            ),
        })
        .collect();
    driver.apply(&mut doc, ops).expect("adds apply");

    let hits = doc.query(rect(1.0, 1.0, 1.0, 1.0));
    let mut expected = ids;
    expected.sort_unstable();
    assert_eq!(hits, expected);
}

#[test]
fn query_reflects_a_change_without_an_explicit_rebuild() {
    support::watchdog();
    let mut doc = support::document();
    let mut driver = Driver::remote();
    let near = driver.id();
    let far = driver.id();
    driver
        .apply(
            &mut doc,
            vec![
                Op::Add {
                    object: group_object(
                        near,
                        ObjId::ROOT,
                        "B",
                        support::identity(),
                        rect(0.0, 0.0, 10.0, 10.0),
                    ),
                },
                Op::Add {
                    object: group_object(
                        far,
                        ObjId::ROOT,
                        "C",
                        support::identity(),
                        rect(100.0, 100.0, 10.0, 10.0),
                    ),
                },
            ],
        )
        .expect("adds apply");
    let window = rect(1.0, 1.0, 1.0, 1.0);
    assert_eq!(doc.query(window), vec![near]);

    let later = driver.id();
    driver
        .apply(
            &mut doc,
            vec![Op::Add {
                object: group_object(
                    later,
                    ObjId::ROOT,
                    "D",
                    support::identity(),
                    rect(2.0, 2.0, 3.0, 3.0),
                ),
            }],
        )
        .expect("the second add applies");
    let mut both = vec![near, later];
    both.sort_unstable();
    assert_eq!(doc.query(window), both);

    driver
        .apply(
            &mut doc,
            vec![Op::Modify {
                id: near,
                patch: support::patch(FieldPatch::Bounds(rect(200.0, 200.0, 10.0, 10.0))),
            }],
        )
        .expect("the modify applies");
    assert_eq!(doc.query(window), vec![later]);

    driver
        .apply(&mut doc, vec![Op::Remove { id: later }])
        .expect("the remove applies");
    assert_eq!(doc.query(window), Vec::<ObjId>::new());
}

#[test]
fn a_nested_transform_moves_the_world_aabb() {
    support::watchdog();
    let mut doc = support::document();
    let mut driver = Driver::remote();
    let parent = driver.id();
    let child = driver.id();
    let translate = fastform_api::Mat2x3::new([1.0, 0.0, 100.0, 0.0, 1.0, 100.0]);
    driver
        .apply(
            &mut doc,
            vec![
                Op::Add {
                    object: group_object(
                        parent,
                        ObjId::ROOT,
                        "B",
                        translate,
                        rect(0.0, 0.0, 10.0, 10.0),
                    ),
                },
                Op::Add {
                    object: group_object(
                        child,
                        parent,
                        "C",
                        support::identity(),
                        rect(0.0, 0.0, 10.0, 10.0),
                    ),
                },
            ],
        )
        .expect("the tree applies");

    // The parent bounds live in ROOT space, the child bounds in parent space:
    // the child lands at `(100, 100)..(110, 110)` in world space.
    assert_eq!(doc.query(rect(1.0, 1.0, 1.0, 1.0)), vec![parent]);
    assert!(doc.query(rect(101.0, 101.0, 1.0, 1.0)).contains(&child));
    let aabb = rect_aabb(translate, rect(0.0, 0.0, 10.0, 10.0));
    assert_eq!(aabb, [100.0, 100.0, 110.0, 110.0]);
}

proptest! {
    #[test]
    fn query_matches_linear_scan_after_every_step(
        decisions in proptest::collection::vec(
            (any::<u8>(), any::<u64>(), any::<u64>()),
            40..=40,
        ),
    ) {
        support::watchdog_for(std::time::Duration::from_secs(8));
        let mut doc = support::document();
        let mut driver = Driver::remote();
        let mut rng = SplitMix64::new(decisions[0].1 ^ decisions[0].2);
        let mut live: Vec<ObjId> = Vec::new();

        for (step, &(kind, value, extra)) in decisions.iter().enumerate() {
            match kind % 5 {
                0 | 1 => {
                    let id = driver.id();
                    let parent = if live.is_empty() || value % 3 == 0 {
                        ObjId::ROOT
                    } else {
                        let index = usize::try_from(value % u64::try_from(live.len()).expect("fits"))
                            .expect("modulo fits usize");
                        live[index]
                    };
                    // Stay well below the depth limit.
                    if depth(&doc, parent) < 40 {
                        let transform = fastform_api::Mat2x3::new([
                            1.0, 0.0, rng.coord(),
                            0.0, 1.0, rng.coord(),
                        ]);
                        let bounds = Rect::new(
                            rng.coord(),
                            rng.coord(),
                            rng.size(),
                            rng.size(),
                        );
                        let set = driver.change(
                            &doc,
                            vec![Op::Add {
                                object: group_object(
                                    id,
                                    parent,
                                    &key_for(extra),
                                    transform,
                                    bounds,
                                ),
                            }],
                        );
                        if doc.apply(&set).is_ok() {
                            live.push(id);
                        }
                    }
                }
                2 => {
                    if let Some(id) = pick(&mut rng, &live) {
                        let bounds = Rect::new(
                            rng.coord(),
                            rng.coord(),
                            rng.size(),
                            rng.size(),
                        );
                        let _ = driver.apply(
                            &mut doc,
                            vec![Op::Modify {
                                id,
                                patch: support::patch(FieldPatch::Bounds(bounds)),
                            }],
                        );
                    }
                }
                3 => {
                    if let Some(id) = pick(&mut rng, &live) {
                        let _ = driver.apply(
                            &mut doc,
                            vec![Op::Move {
                                id,
                                parent: ObjId::ROOT,
                                pos: support::key(&key_for(extra)),
                            }],
                        );
                    }
                }
                _ => {
                    if let Some(id) = pick(&mut rng, &live)
                        && doc.children(id).is_empty()
                    {
                        let _ = driver.apply(&mut doc, vec![Op::Remove { id }]);
                    }
                }
            }

            live.retain(|id| doc.object(*id).is_some());
            let window = random_rect(&mut rng);
            prop_assert_eq!(
                doc.query(window),
                query_oracle(&doc, window),
                "step {}", step
            );
        }
    }
}

fn pick(rng: &mut SplitMix64, live: &[ObjId]) -> Option<ObjId> {
    if live.is_empty() {
        return None;
    }
    let index = usize::try_from(rng.below(u64::try_from(live.len()).expect("fits")))
        .expect("modulo fits usize");
    Some(live[index])
}

fn depth(doc: &Document, mut id: ObjId) -> usize {
    let mut depth = 0;
    while id != ObjId::ROOT {
        let Some(parent) = doc.parent(id) else {
            return usize::MAX;
        };
        id = parent;
        depth += 1;
    }
    depth
}

fn query_covers_every_leaf_when_the_tree_has_several_leaves() {
    support::watchdog();
    let mut doc = support::document();
    let mut driver = Driver::remote();
    let ids: Vec<ObjId> = (0..17).map(|_| driver.id()).collect();
    let ops: Vec<Op> = ids
        .iter()
        .enumerate()
        .map(|(index, id)| Op::Add {
            object: group_object(
                *id,
                ObjId::ROOT,
                &key_for(u64::try_from(index).expect("fits")),
                support::identity(),
                rect(0.0, 0.0, 10.0, 10.0),
            ),
        })
        .collect();
    driver.apply(&mut doc, ops).expect("adds apply");

    let hits = doc.query(rect(0.0, 0.0, 10.0, 10.0));
    let mut expected = ids;
    expected.sort_unstable();
    assert_eq!(hits, expected);
}

fn debug_check_accepts_a_dirty_index_and_the_next_query_rebuilds_it() {
    support::watchdog();
    let mut doc = support::document();
    let mut driver = Driver::remote();
    let id = driver.id();
    driver
        .apply(
            &mut doc,
            vec![Op::Add {
                object: group_object(
                    id,
                    ObjId::ROOT,
                    "A",
                    support::identity(),
                    rect(0.0, 0.0, 10.0, 10.0),
                ),
            }],
        )
        .expect("the add applies");
    assert_eq!(doc.query(rect(0.0, 0.0, 1.0, 1.0)), vec![id]);
    doc.debug_check().expect("clean index is valid");

    driver
        .apply(
            &mut doc,
            vec![Op::Modify {
                id,
                patch: support::patch(FieldPatch::Bounds(rect(100.0, 100.0, 10.0, 10.0))),
            }],
        )
        .expect("the modify applies");
    doc.debug_check().expect("dirty index is legal");
    assert_eq!(doc.query(rect(0.0, 0.0, 1.0, 1.0)), Vec::<ObjId>::new());
    assert_eq!(
        doc.query(rect(100.0, 100.0, 1.0, 1.0)),
        vec![id],
        "the query rebuilt the index after the modify"
    );
    doc.debug_check().expect("rebuilt index is valid");
}

fn hit_test_sanitizes_non_positive_and_non_finite_tolerance() {
    support::watchdog();
    let mut doc = support::document();
    let mut driver = Driver::remote();
    let near = driver.id();
    let far = driver.id();
    driver
        .apply(
            &mut doc,
            vec![
                Op::Add {
                    object: group_object(
                        near,
                        ObjId::ROOT,
                        "A",
                        support::identity(),
                        rect(0.0, 0.0, 10.0, 10.0),
                    ),
                },
                Op::Add {
                    object: group_object(
                        far,
                        ObjId::ROOT,
                        "B",
                        support::identity(),
                        rect(100.0, 100.0, 10.0, 10.0),
                    ),
                },
            ],
        )
        .expect("adds apply");
    let center = fastform_api::Vec2::new(5.0, 5.0);
    let border = fastform_api::Vec2::new(0.0, 5.0);

    assert_eq!(doc.hit_test(border, 0.0), vec![near]);
    assert_eq!(doc.hit_test(center, f32::INFINITY), vec![near]);
    assert_eq!(doc.hit_test(border, -1.0), vec![near]);
    assert_eq!(doc.hit_test(center, f32::NAN), vec![near]);
}

fn hit_test_query_rect_uses_linear_tolerance_padding() {
    support::watchdog();
    let mut doc = support::document();
    let mut driver = Driver::remote();
    let id = driver.id();
    driver
        .apply(
            &mut doc,
            vec![Op::Add {
                object: group_object(
                    id,
                    ObjId::ROOT,
                    "A",
                    support::identity(),
                    rect(95.0, 95.0, 10.0, 10.0),
                ),
            }],
        )
        .expect("the add applies");

    // The point lies inside the object; the query rectangle must cover it.
    assert_eq!(
        doc.hit_test(fastform_api::Vec2::new(100.0, 100.0), 8.0),
        vec![id]
    );

    // A point exactly on the tolerance border of a distant object.
    let mut near = support::document();
    let mut driver = Driver::remote();
    let object = driver.id();
    driver
        .apply(
            &mut near,
            vec![Op::Add {
                object: group_object(
                    object,
                    ObjId::ROOT,
                    "A",
                    support::identity(),
                    rect(10.0, 10.0, 10.0, 10.0),
                ),
            }],
        )
        .expect("the add applies");
    assert_eq!(
        near.hit_test(fastform_api::Vec2::new(9.5, 15.0), 0.5),
        vec![object]
    );
    assert_eq!(
        near.hit_test(fastform_api::Vec2::new(15.0, 9.5), 0.5),
        vec![object]
    );
}

fn hit_test_expands_the_upper_edge_by_addition_not_multiplication() {
    support::watchdog();
    let mut doc = support::document();
    let mut driver = Driver::remote();
    let target = driver.id();
    let anchor = driver.id();
    driver
        .apply(
            &mut doc,
            vec![
                Op::Add {
                    object: group_object(
                        target,
                        ObjId::ROOT,
                        "A",
                        support::identity(),
                        rect(10.0, 10.0, 10.0, 10.0),
                    ),
                },
                Op::Add {
                    object: group_object(
                        anchor,
                        ObjId::ROOT,
                        "B",
                        support::identity(),
                        rect(0.0, 0.0, 30.0, 10.0),
                    ),
                },
            ],
        )
        .expect("adds apply");

    // `target` ends at x = 20; tolerance 8 reaches x = 28, not x = 160.
    let hits = doc.hit_test(fastform_api::Vec2::new(28.5, 15.0), 8.0);
    assert_eq!(hits, vec![anchor]);
}

fn scene_document(bounds: &[Rect]) -> (Document, Vec<ObjId>) {
    let mut doc = support::document();
    let mut driver = Driver::remote();
    let ids: Vec<ObjId> = bounds.iter().map(|_| driver.id()).collect();
    let ops: Vec<Op> = ids
        .iter()
        .zip(bounds)
        .enumerate()
        .map(|(index, (id, bounds))| Op::Add {
            object: group_object(
                *id,
                ObjId::ROOT,
                &key_for(u64::try_from(index).expect("fits")),
                support::identity(),
                *bounds,
            ),
        })
        .collect();
    driver.apply(&mut doc, ops).expect("scene adds apply");
    (doc, ids)
}

/// Pins `hit_test` where f32 tolerance rounding makes R-tree grouping
/// observable: the tree prunes by `aabb_intersects` on the linear query rect
/// but filters leaf entries with `aabb_within_tolerance`.
fn hit_test_index_grouping_is_observable_at_f32_boundaries() {
    support::watchdog();
    let px = 557_914.5_f32;
    let py = 5.0_f32;
    let tolerance = 0.036_682_524_f32;
    let edge_x = 557_914.56_f32;
    let point = fastform_api::Vec2::new(px, py);

    let hit_rect = rect(px - 100.0, 0.0, 200.0, 10.0);
    let far_rect = rect(557_900.0, 1000.0, 10.0, 10.0);
    let edge_rect = rect(edge_x, 0.0, 1024.0, 10.0);
    let tie_rect = rect(px - 100.0, 1000.0, 1224.125, 10.0);
    let near_strip_rect = rect(px - 100.0, 1000.0, 200.0, 10.0);
    let negative_rect = rect(-10_000_000.0, 0.0, 10.0, 10.0);

    // Scene A: id0=hit_rect, ids1..=15=far_rect, id16=edge_rect.
    let mut scene_a = vec![hit_rect];
    scene_a.extend(std::iter::repeat_n(far_rect, 15));
    scene_a.push(edge_rect);
    let (mut doc, ids) = scene_document(&scene_a);
    assert_eq!(doc.hit_test(point, tolerance), vec![ids[0]], "scene A");

    // Scene A2: id0=edge_rect, id1=hit_rect, ids2..=16=far_rect.
    let mut scene_a2 = vec![edge_rect, hit_rect];
    scene_a2.extend(std::iter::repeat_n(far_rect, 15));
    let (mut doc, ids) = scene_document(&scene_a2);
    assert_eq!(doc.hit_test(point, tolerance), vec![ids[1]], "scene A2");

    // Scene B: id0=hit_rect, ids1..=14=far_rect, id15=tie_rect, id16=edge_rect.
    let mut scene_b = vec![hit_rect];
    scene_b.extend(std::iter::repeat_n(far_rect, 14));
    scene_b.push(tie_rect);
    scene_b.push(edge_rect);
    let (mut doc, ids) = scene_document(&scene_b);
    assert_eq!(
        doc.hit_test(point, tolerance),
        vec![ids[16], ids[0]],
        "scene B"
    );

    // Scene C: id0=hit_rect, ids1..=15=near_strip_rect, ids16..=31=edge_rect.
    let mut scene_c = vec![hit_rect];
    scene_c.extend(std::iter::repeat_n(near_strip_rect, 15));
    scene_c.extend(std::iter::repeat_n(edge_rect, 16));
    let (mut doc, ids) = scene_document(&scene_c);
    assert_eq!(doc.hit_test(point, tolerance), vec![ids[0]], "scene C");

    // Scene E: negative coords, id0=edge_rect, id1=hit_rect, ids2..=16=negative_rect.
    let mut scene_e = vec![edge_rect, hit_rect];
    scene_e.extend(std::iter::repeat_n(negative_rect, 15));
    let (mut doc, ids) = scene_document(&scene_e);
    assert_eq!(doc.hit_test(point, tolerance), vec![ids[1]], "scene E");
}

#[test]
fn added_mutation_guard_cases() {
    debug_check_accepts_a_dirty_index_and_the_next_query_rebuilds_it();
    hit_test_expands_the_upper_edge_by_addition_not_multiplication();
    hit_test_index_grouping_is_observable_at_f32_boundaries();
    hit_test_query_rect_uses_linear_tolerance_padding();
    hit_test_sanitizes_non_positive_and_non_finite_tolerance();
    query_covers_every_leaf_when_the_tree_has_several_leaves();
}
