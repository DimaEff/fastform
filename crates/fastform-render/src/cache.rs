//! The mesh cache: key-driven invalidation with deterministic LRU eviction.
//!
//! `render` does not know what a brush is. The host rebuilds a mesh through
//! [`MeshCache::get_or_build`] and supplies the key: when any input that
//! shaped the geometry — transform, style, sample count or the opaque brush
//! parameters — changed, the key changes and the mesh is rebuilt. Eviction
//! walks a `BTreeMap`, so the order is the same on every run.

use std::collections::BTreeMap;
use std::mem::size_of;

use fastform_api::{ObjId, Vertex};

use crate::mesh::{Mesh, MeshBuilder};

/// The vertex capacity of one cached mesh.
///
/// It matches the per-stroke limit of the T0 brush (`design/46 §3.2`); the
/// cache never knows whether the brush actually fills it.
const MAX_MESH_VERTICES: usize = 65_536;

/// The index capacity of one cached mesh.
const MAX_MESH_INDICES: usize = 196_656;

/// The appearance inputs of a mesh key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StyleKey {
    /// `StrokeStyle.size` as raw bits.
    pub size_bits: u32,
    /// The packed `RGBA8` colour.
    pub color: u32,
    /// `StrokeStyle.opacity` as raw bits.
    pub opacity_bits: u32,
}

/// Everything that changes the geometry of one object's mesh.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MeshKey {
    /// The world transform, baked into the vertices, as raw bits.
    pub transform: [u32; 6],
    /// The stroke appearance.
    pub style: StyleKey,
    /// The number of samples the mesh was built from.
    pub sample_count: u32,
    /// `FNV-1a` of the opaque brush parameters.
    pub extra_hash: u64,
}

/// One cache slot.
#[derive(Clone, Debug, PartialEq)]
pub struct CacheEntry {
    /// The inputs the mesh was built from.
    pub key: MeshKey,
    /// The prepared geometry.
    pub mesh: Mesh,
    /// The logical access counter used for LRU eviction.
    pub last_used: u64,
}

/// A bounded mesh cache.
#[derive(Debug)]
pub struct MeshCache {
    budget_bytes: usize,
    used_bytes: usize,
    clock: u64,
    entries: BTreeMap<ObjId, CacheEntry>,
}

impl MeshCache {
    /// Creates a cache that may hold at most `budget_bytes` of mesh data.
    #[must_use]
    pub fn new(budget_bytes: usize) -> Self {
        Self {
            budget_bytes,
            used_bytes: 0,
            clock: 0,
            entries: BTreeMap::new(),
        }
    }

    /// Returns the mesh of `id` for `key`, rebuilding it when it is missing or stale.
    ///
    /// `build` runs only when the key changed; it receives a builder sized for
    /// the largest stroke and must not grow it. A stale entry is replaced,
    /// not kept: the cache holds at most one mesh per object.
    ///
    /// # Panics
    ///
    /// Panics only if the entry inserted above is absent. Eviction never
    /// drops the newest entry while another one exists, so that cannot
    /// happen.
    #[must_use]
    pub fn get_or_build(
        &mut self,
        id: ObjId,
        key: MeshKey,
        build: impl FnOnce(&mut MeshBuilder),
    ) -> &Mesh {
        self.clock = self.clock.wrapping_add(1);
        let now = self.clock;

        let cached = self.entries.get(&id).is_some_and(|entry| entry.key == key);
        if cached {
            let entry = self
                .entries
                .get_mut(&id)
                .expect("the entry was found above");
            entry.last_used = now;
            return &entry.mesh;
        }

        let mut builder = MeshBuilder::with_capacity(MAX_MESH_VERTICES, MAX_MESH_INDICES);
        build(&mut builder);
        let mesh = builder.into_mesh();
        let bytes = mesh_bytes(&mesh);
        if let Some(old) = self.entries.remove(&id) {
            self.used_bytes = self.used_bytes.saturating_sub(mesh_bytes(&old.mesh));
        }
        self.entries.insert(
            id,
            CacheEntry {
                key,
                mesh,
                last_used: now,
            },
        );
        self.used_bytes += bytes;
        self.evict();
        &self
            .entries
            .get(&id)
            .expect("the entry was inserted above")
            .mesh
    }

    /// Returns the cached mesh of `id` without touching its recency.
    ///
    /// This is the read-only side of [`Self::get_or_build`]; the scene builder
    /// needs it to expose the cache as a [`MeshSource`](crate::MeshSource).
    #[must_use]
    pub fn get(&self, id: ObjId) -> Option<&Mesh> {
        self.entries.get(&id).map(|entry| &entry.mesh)
    }

    /// Returns the number of cached meshes.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Returns whether the cache is empty.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Drops the least recently used entries until the budget is met.
    ///
    /// The newest entry is never the victim while another one exists, so
    /// `get_or_build` can always return a reference. A single entry larger
    /// than the whole budget is kept, because dropping it would not help.
    fn evict(&mut self) {
        while self.used_bytes > self.budget_bytes && self.entries.len() > 1 {
            let Some(victim) = self
                .entries
                .iter()
                .min_by_key(|(id, entry)| (entry.last_used, **id))
                .map(|(id, _)| *id)
            else {
                break;
            };
            if let Some(removed) = self.entries.remove(&victim) {
                self.used_bytes = self.used_bytes.saturating_sub(mesh_bytes(&removed.mesh));
            }
        }
    }
}

/// The bytes a mesh occupies, excluding allocator overhead.
fn mesh_bytes(mesh: &Mesh) -> usize {
    mesh.vertices.len() * size_of::<Vertex>() + mesh.indices.len() * size_of::<u32>()
}
