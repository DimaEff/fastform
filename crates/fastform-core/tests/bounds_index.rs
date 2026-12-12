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
    let mut doc = support::document();
    assert_eq!(doc.query(rect(-1.0, -1.0, 2.0, 2.0)), Vec::<ObjId>::new());
}

#[test]
fn query_returns_live_objects_sorted_by_id() {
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
