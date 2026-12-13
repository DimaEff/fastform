//! Host-provided bundle inventory: the trust anchor for `Builtin` plugins
//! (`design/47 §1.2`).

use std::collections::BTreeMap;

use fastform_api::{PluginId, PrefixVersion};

use crate::Hash;

/// The pinned artifact of one bundled plugin.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BundleEntry {
    /// Exact version the bundle ships.
    pub version: PrefixVersion,
    /// Host API level the bundled artifact targets.
    pub api_level: u32,
    /// Pinned descriptor-tree hash.
    pub tree_hash: Hash,
    /// Address of the packed descriptor tree.
    pub artifact_hash: Hash,
}

/// The host's bundle inventory, keyed by plugin id.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BundleInventory(BTreeMap<PluginId, BundleEntry>);

impl BundleInventory {
    /// Builds an inventory from `(plugin id, entry)` pairs.
    ///
    /// A later pair with the same id replaces an earlier one.
    #[must_use]
    pub fn new(entries: impl IntoIterator<Item = (PluginId, BundleEntry)>) -> Self {
        Self(entries.into_iter().collect())
    }

    /// Returns an inventory with no bundled plugins.
    #[must_use]
    pub fn empty() -> Self {
        Self(BTreeMap::new())
    }

    /// Returns the pinned entry for `id`, if the bundle contains it.
    #[must_use]
    pub fn get(&self, id: &PluginId) -> Option<&BundleEntry> {
        self.0.get(id)
    }
}

#[cfg(test)]
mod tests {
    use fastform_api::{PluginId, PrefixVersion};

    use super::*;

    fn plugin_id(text: &str) -> PluginId {
        PluginId::new(text).expect("valid plugin id")
    }

    fn entry() -> BundleEntry {
        BundleEntry {
            version: PrefixVersion::new(0, 1, 0),
            api_level: 1,
            tree_hash: Hash::from_bytes([7; 32]),
            artifact_hash: Hash::from_bytes([8; 32]),
        }
    }

    #[test]
    fn empty_inventory_has_no_entries() {
        let inventory = BundleInventory::empty();
        assert_eq!(inventory.get(&plugin_id("com.example.brush")), None);
    }

    #[test]
    fn new_inventory_returns_entries_by_id() {
        let brush = plugin_id("com.example.brush");
        let pencil = plugin_id("com.example.pencil");
        let inventory = BundleInventory::new([
            (brush.clone(), entry()),
            (
                pencil.clone(),
                BundleEntry {
                    version: PrefixVersion::new(0, 2, 0),
                    ..entry()
                },
            ),
        ]);

        assert_eq!(inventory.get(&brush), Some(&entry()));
        assert_eq!(
            inventory.get(&pencil).map(|found| found.version),
            Some(PrefixVersion::new(0, 2, 0))
        );
        assert_eq!(inventory.get(&plugin_id("com.example.missing")), None);
    }

    #[test]
    fn later_duplicate_id_wins() {
        let brush = plugin_id("com.example.brush");
        let inventory = BundleInventory::new([
            (brush.clone(), entry()),
            (
                brush.clone(),
                BundleEntry {
                    version: PrefixVersion::new(9, 9, 9),
                    ..entry()
                },
            ),
        ]);

        assert_eq!(
            inventory.get(&brush).map(|found| found.version),
            Some(PrefixVersion::new(9, 9, 9))
        );
    }
}
