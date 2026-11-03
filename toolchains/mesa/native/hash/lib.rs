// SPDX-License-Identifier: MIT
#![no_std]
pub use rustc_hash_core::*;
pub type FxHashMap<K,V> = hashbrown::HashMap<K,V,FxBuildHasher>;
pub type FxHashSet<K> = hashbrown::HashSet<K,FxBuildHasher>;
