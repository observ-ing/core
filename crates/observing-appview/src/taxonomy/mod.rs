//! In-process taxonomy resolution: GBIF Backbone or Catalogue of Life
//! lookups with optional Wikidata enrichment, plus in-memory Moka caches.
//!
//! Replaces the previous `observing-taxonomy` HTTP service. The route
//! handlers in [`crate::routes::taxonomy`] call into [`gbif::GbifClient`]
//! directly; response shapes are still defined in [`crate::taxonomy_client`]
//! so TypeScript bindings remain stable.

pub mod col;
pub mod gbif;
pub mod wikidata;

pub use col::ColClient;
pub use gbif::{CacheStats, GbifClient, GbifError};
