//! A thousand random changes, undos and redos against a reference model
//! (`design/46 §1.8`).

mod support;

use std::collections::BTreeSet;

use fastform_api::{DocView, FieldPatch, Mat2x3, ObjId, Op, Patch, PluginId, Rect};
use fastform_core::Document;

use support::{Canonical, Driver, SplitMix64, group_object, key_for, query_oracle_in_canonical};

/// The reference model: the canonical state plus the two history stacks. Each
/// fixture set is its own gesture, so one undo reverts one successful set.
struct Model {
    undo: Vec<Canonical>,
    redo: Vec<Canonical>,
    current: Canonical,
}

impl Model {
    fn new(state: Canonical) -> Self {
        Self {
            undo: Vec::new(),
            redo: Vec::new(),
            current: state,
        }
    }

    fn applied(&mut self, before: Canonical, after: Canonical) {
        self.undo.push(before);
        self.redo.clear();
        trim(&mut self.undo);
        self.current = after;
    }

    fn undo(&mut self) {
        let after = self.current.clone();
        let before = self.undo.pop().expect("the undo stack is non-empty");
        self.redo.push(after.clone());
        // Undoing an `Add` is a `Remove`, which leaves a tombstone for every id
        // the gesture created, even one it removed again in the same set;
        // undoing a `Remove` of a pre-existing id is an `Add`, which drops that
        // id's tombstone. Everything older survives.
        let before_live: BTreeSet<ObjId> = before.objects.iter().map(|record| record.id).collect();
        let after_live: BTreeSet<ObjId> = after.objects.iter().map(|record| record.id).collect();
        let before_tombs: BTreeSet<ObjId> = before.tombstones.iter().copied().collect();
        let after_tombs: BTreeSet<ObjId> = after.tombstones.iter().copied().collect();
        let removed: BTreeSet<ObjId> = before_live.difference(&after_live).copied().collect();
        let mut tombstones: BTreeSet<ObjId> = before_tombs.difference(&removed).copied().collect();
        tombstones.extend(after_live.difference(&before_live).copied());
        tombstones.extend(
            after_tombs
                .difference(&before_tombs)
                .filter(|id| !removed.contains(id))
                .copied(),
        );
        self.current = Canonical {
            objects: before.objects,
            children: before.children,
            tombstones: tombstones.into_iter().collect(),
        };
    }

    fn redo(&mut self) {
        self.undo.push(self.current.clone());
        trim(&mut self.undo);
        self.current = self.redo.pop().expect("the redo stack is non-empty");
    }
}

fn trim(stack: &mut Vec<Canonical>) {
    if stack.len() > 256 {
        let excess = stack.len() - 256;
        stack.drain(..excess);
    }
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

fn pick(rng: &mut SplitMix64, live: &[ObjId]) -> Option<ObjId> {
    if live.is_empty() {
        return None;
    }
    let index = usize::try_from(rng.below(u64::try_from(live.len()).expect("fits")))
        .expect("modulo fits usize");
    Some(live[index])
}

fn key(counter: &mut u64) -> String {
    let text = key_for(*counter);
    *counter = counter.saturating_add(1);
    text
}

fn random_ops(
    rng: &mut SplitMix64,
    driver: &mut Driver,
    doc: &Document,
    live: &[ObjId],
    positions: &mut u64,
    namespace: &PluginId,
) -> Vec<Op> {
    let count = usize::try_from(rng.below(3)).expect("below 3 fits usize") + 1;
    let mut ops = Vec::new();
    for _ in 0..count {
        match rng.next_u32() % 9 {
            0..=2 => {
                let parent = if live.is_empty() || rng.below(3) == 0 {
                    ObjId::ROOT
                } else {
                    let index =
                        usize::try_from(rng.below(u64::try_from(live.len()).expect("fits")))
                            .expect("modulo fits usize");
                    live[index]
                };
                if depth(doc, parent) >= 40 {
                    continue;
                }
                let id = driver.id();
                let transform = Mat2x3::new([1.0, 0.0, rng.coord(), 0.0, 1.0, rng.coord()]);
                let bounds = Rect::new(rng.coord(), rng.coord(), rng.size(), rng.size());
                ops.push(Op::Add {
                    object: group_object(id, parent, &key(positions), transform, bounds),
                });
            }
            3 => {
                if let Some(id) = pick(rng, live)
                    && doc.children(id).is_empty()
                {
                    ops.push(Op::Remove { id });
                }
            }
            4 => {
                if let Some(id) = pick(rng, live) {
                    let bounds = Rect::new(rng.coord(), rng.coord(), rng.size(), rng.size());
                    ops.push(Op::Modify {
                        id,
                        patch: Patch {
                            fields: vec![FieldPatch::Bounds(bounds)],
                        },
                    });
                }
            }
            5 => {
                if let Some(id) = pick(rng, live) {
                    let transform = Mat2x3::new([1.0, 0.0, rng.coord(), 0.0, 1.0, rng.coord()]);
                    ops.push(Op::Modify {
                        id,
                        patch: Patch {
                            fields: vec![FieldPatch::Transform(transform)],
                        },
                    });
                }
            }
            6 => {
                if let Some(id) = pick(rng, live) {
                    ops.push(Op::Move {
                        id,
                        parent: ObjId::ROOT,
                        pos: support::key(&key(positions)),
                    });
                }
            }
            7 => {
                if let Some(id) = pick(rng, live) {
                    ops.push(Op::Ext {
                        id,
                        ns: namespace.clone(),
                        before: None,
                        after: Some(vec![u8::try_from(rng.below(256)).expect("fits")]),
                    });
                }
            }
            _ => {
                if let Some(id) = pick(rng, live) {
                    ops.push(Op::Modify {
                        id,
                        patch: Patch {
                            fields: vec![FieldPatch::Pos(support::key(&key(positions)))],
                        },
                    });
                }
            }
        }
    }
    ops.retain(|op| !matches!(op, Op::Modify { patch, .. } if patch.fields.is_empty()));
    ops
}

fn live_ids(doc: &Document) -> Vec<ObjId> {
    doc.to_decoded()
        .0
        .objects
        .iter()
        .map(|record| record.id)
        .collect()
}

#[test]
fn thousand_random_undo_redo_steps_match_the_reference_model() {
    support::watchdog_for(std::time::Duration::from_secs(12));
    let mut doc = support::document();
    let mut driver = Driver::remote();
    let mut rng = SplitMix64::new(0x5EED);
    let mut model = Model::new(support::canonical(&doc));
    let mut live = Vec::new();
    let mut positions = 0_u64;
    let namespace = PluginId::new("com.example.ext").expect("valid namespace");

    for step in 0..1000 {
        match rng.next_u32() % 7 {
            0..=3 => {
                let ops = random_ops(
                    &mut rng,
                    &mut driver,
                    &doc,
                    &live,
                    &mut positions,
                    &namespace,
                );
                // An empty set is a no-op that leaves history and redo alone;
                // skip it so the model is not asked to model a non-change.
                if !ops.is_empty() {
                    let set = driver.change(&doc, ops);
                    if doc.apply(&set).is_ok() {
                        let after = support::canonical(&doc);
                        let before = model.current.clone();
                        live = live_ids(&doc);
                        model.applied(before, after);
                    }
                }
            }
            4 => {
                if doc.undo().expect("undo runs").is_some() {
                    model.undo();
                } else {
                    assert!(model.undo.is_empty(), "model has an undo entry");
                }
            }
            5 => {
                if doc.redo().expect("redo runs").is_some() {
                    model.redo();
                } else {
                    assert!(model.redo.is_empty(), "model has a redo entry");
                }
            }
            _ => doc.debug_check().expect("invariants hold"),
        }

        let canonical = support::canonical(&doc);
        assert_eq!(
            canonical, model.current,
            "canonical state diverged at step {step}"
        );
        let window = Rect::new(rng.coord(), rng.coord(), rng.size(), rng.size());
        assert_eq!(
            doc.query(window),
            query_oracle_in_canonical(&canonical, window),
            "query diverged at step {step}"
        );
    }
}
