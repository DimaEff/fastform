//! Capability rights, host-issued tokens and the grant table.
//!
//! `design/45 §11.1` fixes the shape of [`CapToken`]: an opaque
//! `(slot, generation)` pair that names an entry in a host-owned table, never
//! a serialised right. `design/41 §8.2` fixes the three properties:
//!
//! - **Unforgeable:** the slot must exist in the host table, so a plugin
//!   cannot mint a token from bytes.
//! - **Revocable:** [`GrantTable::revoke_all`] bumps the generation; tokens
//!   issued before it die, tokens issued after it live.
//! - **Narrowable:** [`GrantTable::narrow`] derives a token that keeps at most
//!   one right of its parent, so a right never widens.
//!
//! The second key is the user grant: [`GrantTable::issue`] refuses a right
//! that was not explicitly granted, so a manifest update alone cannot gain
//! access. The tier ceiling from `design/41 §8.3` is a separate host policy;
//! this module only proves the token and grant shapes.

use alloc::collections::{BTreeMap, BTreeSet};
use core::cell::RefCell;

use crate::version::PluginId;

/// The plugin id that [`GrantTable::fixture`] grants every right to.
///
/// It is a test fixture, not a production default: [`GrantTable::empty`] is
/// the deny-by-default table.
const FIXTURE_PLUGIN_ID: &str = "com.example.x";

/// A right a plugin can hold.
///
/// The discriminants are explicit so the set can grow without renumbering;
/// like [`crate::ErrorCode`], the numbers are stable once released.
#[repr(i32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Cap {
    /// Read the current selection.
    DocumentReadSelection = 0,
    /// Read the current page.
    DocumentReadPage = 1,
    /// Read the whole document.
    DocumentReadAll = 2,
    /// Write inside the plugin's own layer.
    DocumentWriteOwnLayer = 3,
    /// Write the shared scene.
    DocumentWriteScene = 4,
    /// Read embedded document resources (PDF, 3D, images).
    DocumentResourcesRead = 5,
    /// Use the plugin's own storage namespace.
    StorageOwn = 6,
    /// Open network connections through the host broker.
    Network = 7,
    /// Read the clipboard.
    ClipboardRead = 8,
    /// Invoke an AI service through the host.
    AiInvoke = 9,
    /// Talk to another plugin.
    InteropOtherPlugin = 10,
    /// Display an embedded media type.
    EmbeddedMedia = 11,
}

impl Cap {
    /// Every right, in numeric order.
    pub const ALL: [Self; 12] = [
        Self::DocumentReadSelection,
        Self::DocumentReadPage,
        Self::DocumentReadAll,
        Self::DocumentWriteOwnLayer,
        Self::DocumentWriteScene,
        Self::DocumentResourcesRead,
        Self::StorageOwn,
        Self::Network,
        Self::ClipboardRead,
        Self::AiInvoke,
        Self::InteropOtherPlugin,
        Self::EmbeddedMedia,
    ];
}

/// The error returned when a token is missing, forged, stale or too narrow.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Denied;

/// An opaque capability descriptor: an index into the host table.
///
/// The value is plain data and crosses the C ABI; it grants nothing by
/// itself, because a slot only resolves inside the table that issued it.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct CapToken {
    /// Index of the token entry in the issuing table.
    pub slot: u32,
    /// Table generation at issue time; a revocation bumps it.
    pub generation: u32,
}

/// One user grant for a `(plugin, right)` pair.
#[derive(Clone, Copy, Debug)]
struct Grant {
    /// Only a human-confirmed grant is inserted in M1.
    granted_by_user: bool,
    /// Table generation at which the grant was recorded.
    granted_at: u32,
}

impl Grant {
    /// A grant is effective from the generation it was recorded at.
    const fn is_effective(self, generation: u32) -> bool {
        self.granted_by_user && self.granted_at <= generation
    }
}

/// One issued token: its plugin, the generation it belongs to and its rights.
#[derive(Clone, Debug)]
struct Slot {
    plugin: PluginId,
    generation: u32,
    caps: BTreeSet<Cap>,
}

/// Mutable state behind the table's interior mutability.
#[derive(Debug)]
struct State {
    /// The second key: `(plugin, right) -> user grant`.
    grants: BTreeMap<(PluginId, Cap), Grant>,
    /// Issued tokens by slot.
    slots: BTreeMap<u32, Slot>,
    /// The next free slot; never reused within a table.
    next_slot: u32,
    /// Current generation; [`GrantTable::revoke_all`] bumps it.
    generation: u32,
}

/// The host-owned table that issues and validates [`CapToken`]s.
///
/// `issue` and `revoke_all` take `&self`: a host keeps one table behind a
/// shared handle and mutates it through [`RefCell`]. The table is not `Sync`;
/// a host serialises access, matching the "capabilities are checked on every
/// boundary" rule rather than a lock-free design.
#[derive(Debug)]
pub struct GrantTable {
    state: RefCell<State>,
}

impl GrantTable {
    /// A table with no grants: every issue is denied.
    #[must_use]
    pub const fn empty() -> Self {
        Self {
            state: RefCell::new(State {
                grants: BTreeMap::new(),
                slots: BTreeMap::new(),
                next_slot: 0,
                generation: 0,
            }),
        }
    }

    /// A table that grants every right to the fixture plugin
    /// (`com.example.x`).
    ///
    /// It exists so tests and future host fixtures start from an allowed
    /// state; production code uses [`Self::empty`] plus explicit grants.
    ///
    /// # Panics
    ///
    /// Panics only if the fixture plugin id stopped being a valid plugin id,
    /// which the contract tests pin.
    #[must_use]
    pub fn fixture() -> Self {
        let table = Self::empty();
        let plugin = PluginId::new(FIXTURE_PLUGIN_ID).expect("the fixture plugin id is valid");
        table.grant(&plugin, &Cap::ALL);
        table
    }

    /// Records a user grant for every right in `caps`.
    ///
    /// A later [`Self::issue`] for the same pair succeeds; issuing before the
    /// grant is denied. Grants survive [`Self::revoke_all`]: revocation kills
    /// tokens, not the user's decision.
    pub fn grant(&self, plugin: &PluginId, caps: &[Cap]) {
        let mut state = self.state.borrow_mut();
        let granted_at = state.generation;
        for &cap in caps {
            state.grants.insert(
                (plugin.clone(), cap),
                Grant {
                    granted_by_user: true,
                    granted_at,
                },
            );
        }
    }

    /// Issues a token carrying exactly `caps` for `plugin`.
    ///
    /// # Errors
    ///
    /// Returns [`Denied`] when any requested right has no effective user
    /// grant or when the slot space is exhausted. The token is not created
    /// unless every right is granted.
    pub fn issue(&self, plugin: PluginId, caps: &[Cap]) -> Result<CapToken, Denied> {
        let mut state = self.state.borrow_mut();
        for &cap in caps {
            let grant = state.grants.get(&(plugin.clone(), cap)).ok_or(Denied)?;
            if !grant.is_effective(state.generation) {
                return Err(Denied);
            }
        }

        let slot = state.next_slot;
        state.next_slot = state.next_slot.checked_add(1).ok_or(Denied)?;
        let generation = state.generation;
        state.slots.insert(
            slot,
            Slot {
                plugin,
                generation,
                caps: caps.iter().copied().collect(),
            },
        );
        Ok(CapToken { slot, generation })
    }

    /// Checks that `token` is live and carries `need`.
    ///
    /// A slot that was never issued is forged; a generation that no longer
    /// matches the entry is stale; a right absent from the entry is denied.
    ///
    /// # Errors
    ///
    /// Returns [`Denied`] when the slot is unknown, the generation is stale,
    /// or the token does not carry `need`.
    pub fn check(&self, token: CapToken, need: Cap) -> Result<(), Denied> {
        let state = self.state.borrow();
        let slot = state.slots.get(&token.slot).ok_or(Denied)?;
        if slot.generation != token.generation || !slot.caps.contains(&need) {
            return Err(Denied);
        }
        Ok(())
    }

    /// Derives a token that keeps only `keep`.
    ///
    /// A derived token can never widen: `keep` must be a right the parent
    /// token already holds, and the child carries nothing else.
    ///
    /// # Errors
    ///
    /// Returns [`Denied`] when the parent is forged or stale, when it does
    /// not carry `keep`, or when the slot space is exhausted.
    pub fn narrow(&self, token: CapToken, keep: Cap) -> Result<CapToken, Denied> {
        let mut state = self.state.borrow_mut();
        let (plugin, generation) = {
            let slot = state.slots.get(&token.slot).ok_or(Denied)?;
            if slot.generation != token.generation || !slot.caps.contains(&keep) {
                return Err(Denied);
            }
            (slot.plugin.clone(), slot.generation)
        };

        let slot = state.next_slot;
        state.next_slot = state.next_slot.checked_add(1).ok_or(Denied)?;
        let mut caps = BTreeSet::new();
        caps.insert(keep);
        state.slots.insert(
            slot,
            Slot {
                plugin,
                generation,
                caps,
            },
        );
        Ok(CapToken { slot, generation })
    }

    /// Revokes every issued token by bumping the table generation.
    ///
    /// Slots are cleared, so an old `(slot, generation)` pair can never
    /// resolve again: slot numbers are monotone and are not reused even
    /// across revocations. User grants are kept.
    pub fn revoke_all(&self) {
        let mut state = self.state.borrow_mut();
        state.slots.clear();
        state.generation = state.generation.saturating_add(1);
    }
}

/// Checks `need` against `token` in `table`.
///
/// This is the free-function form of [`GrantTable::check`] for call sites
/// that already hold a table reference.
///
/// # Errors
///
/// Returns [`Denied`] under the same conditions as
/// [`GrantTable::check`].
pub fn check_cap(table: &GrantTable, token: CapToken, need: Cap) -> Result<(), Denied> {
    table.check(token, need)
}

#[cfg(test)]
mod tests {
    use super::Grant;

    #[test]
    fn grant_is_effective_only_for_a_user_grant_not_in_the_future() {
        assert!(
            Grant {
                granted_by_user: true,
                granted_at: 0,
            }
            .is_effective(0)
        );
        assert!(
            Grant {
                granted_by_user: true,
                granted_at: 5,
            }
            .is_effective(5)
        );
        assert!(
            !Grant {
                granted_by_user: true,
                granted_at: 6,
            }
            .is_effective(5)
        );
        assert!(
            !Grant {
                granted_by_user: false,
                granted_at: 0,
            }
            .is_effective(0)
        );
        assert!(
            !Grant {
                granted_by_user: false,
                granted_at: 0,
            }
            .is_effective(5)
        );
    }
}
