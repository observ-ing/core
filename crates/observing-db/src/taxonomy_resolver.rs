//! Cache-backed taxonomy resolver.
//!
//! Fronts the `taxa` table with a write-through cache pattern: lookups hit
//! the local cache first; on miss, an injected upstream source produces the
//! target taxon plus its ancestor chain, which the resolver persists before
//! returning the target.
//!
//! Both the upstream and the cache are abstracted behind traits so the
//! orchestration here is independently testable. The GBIF-backed upstream
//! lives in `observing-appview`; the production cache impl is over
//! `sqlx::PgPool` (provided in this module).

use crate::taxa::{self, TaxonRow};
use crate::taxon_key::TaxonKey;
use std::fmt;

/// Errors surfaced by the resolver.
#[derive(Debug)]
pub enum ResolveError {
    /// Database access failed (cache lookup, upsert, …).
    Cache(sqlx::Error),
    /// The upstream taxonomy source failed (HTTP, parse, …).
    Upstream(String),
}

impl fmt::Display for ResolveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Cache(e) => write!(f, "taxonomy cache: {e}"),
            Self::Upstream(e) => write!(f, "taxonomy upstream: {e}"),
        }
    }
}

impl std::error::Error for ResolveError {}

impl From<sqlx::Error> for ResolveError {
    fn from(e: sqlx::Error) -> Self {
        Self::Cache(e)
    }
}

/// A target taxon plus the ancestors needed to populate its denormalized
/// classification, normalized to the shape of `taxa` rows so the resolver
/// can persist them without further translation.
///
/// `target_key` identifies which row in `rows` is the queried taxon —
/// ancestors come along so the cache is warmed in one shot.
#[derive(Debug, Clone)]
pub struct UpstreamMatch {
    pub target_key: TaxonKey,
    pub rows: Vec<TaxonRow>,
}

/// External taxonomy source the resolver delegates to on cache miss.
pub trait TaxonomyUpstream {
    /// The checklist this upstream serves, as the `source` of its `taxa` rows
    /// and the prefix of its keys (`gbif`, `col`). The resolver only answers
    /// from cached rows and keys of this source.
    fn source(&self) -> &'static str;

    fn match_name(
        &self,
        scientific_name: &str,
        kingdom_hint: Option<&str>,
    ) -> impl std::future::Future<Output = Result<Option<UpstreamMatch>, ResolveError>> + Send;

    /// The ancestor the upstream falls back to when it can't match the name
    /// itself (e.g. the genus of a species it doesn't have), which
    /// [`match_name`](Self::match_name) reports as no match. `Ok(None)` when
    /// the name matches directly or not at all.
    fn match_name_fallback(
        &self,
        scientific_name: &str,
        kingdom_hint: Option<&str>,
    ) -> impl std::future::Future<Output = Result<Option<UpstreamMatch>, ResolveError>> + Send;

    fn get_by_key(
        &self,
        taxon_key: &TaxonKey,
    ) -> impl std::future::Future<Output = Result<Option<UpstreamMatch>, ResolveError>> + Send;
}

/// Local cache the resolver consults before reaching for the upstream.
pub trait TaxonomyCache {
    fn get_by_name(
        &self,
        scientific_name: &str,
        kingdom_hint: Option<&str>,
        source: &str,
    ) -> impl std::future::Future<Output = Result<Option<TaxonRow>, sqlx::Error>> + Send;

    fn get_by_key(
        &self,
        taxon_key: &TaxonKey,
    ) -> impl std::future::Future<Output = Result<Option<TaxonRow>, sqlx::Error>> + Send;

    fn upsert_many(
        &self,
        rows: &[TaxonRow],
    ) -> impl std::future::Future<Output = Result<(), sqlx::Error>> + Send;
}

/// Production cache impl backed by Postgres via the [`crate::taxa`] module.
impl TaxonomyCache for sqlx::PgPool {
    async fn get_by_name(
        &self,
        scientific_name: &str,
        kingdom_hint: Option<&str>,
        source: &str,
    ) -> Result<Option<TaxonRow>, sqlx::Error> {
        taxa::get_by_name(self, scientific_name, kingdom_hint, source).await
    }

    async fn get_by_key(&self, taxon_key: &TaxonKey) -> Result<Option<TaxonRow>, sqlx::Error> {
        taxa::get_by_key(self, taxon_key).await
    }

    async fn upsert_many(&self, rows: &[TaxonRow]) -> Result<(), sqlx::Error> {
        taxa::upsert_many(self, rows).await
    }
}

/// Cache-backed taxon resolver. Looks up the local cache first; on miss,
/// queries `upstream`, persists the returned rows, and returns the target.
pub struct Resolver<'a, C: TaxonomyCache, U: TaxonomyUpstream> {
    cache: &'a C,
    upstream: &'a U,
}

impl<'a, C: TaxonomyCache, U: TaxonomyUpstream> Resolver<'a, C, U> {
    pub fn new(cache: &'a C, upstream: &'a U) -> Self {
        Self { cache, upstream }
    }

    /// Resolve by scientific name with an optional kingdom hint. Returns
    /// `Ok(None)` if upstream has no match for the name.
    ///
    /// Without a kingdom, the cache isn't consulted: it holds whichever
    /// readings of a homonym happen to have been fetched, so it can't tell
    /// "Anisoptera" (the dragonflies) from *Anisoptera* (the trees), and would
    /// answer with one of them where the upstream reports the name as
    /// ambiguous.
    pub async fn resolve_by_name(
        &self,
        scientific_name: &str,
        kingdom_hint: Option<&str>,
    ) -> Result<Option<TaxonRow>, ResolveError> {
        if let Some(kingdom) = kingdom_hint {
            if let Some(row) = self
                .cache
                .get_by_name(scientific_name, Some(kingdom), self.upstream.source())
                .await?
            {
                return Ok(Some(row));
            }
        }
        let Some(m) = self
            .upstream
            .match_name(scientific_name, kingdom_hint)
            .await?
        else {
            return Ok(None);
        };
        let target_key = m.target_key;
        self.cache.upsert_many(&m.rows).await?;
        Ok(m.rows.into_iter().find(|r| r.taxon_key == target_key))
    }

    /// The ancestor the upstream falls back to for a name it can't match
    /// (see [`TaxonomyUpstream::match_name_fallback`]), persisted like any
    /// other match. Always asks the upstream: the cache is keyed by the
    /// taxon's own name, so it can't answer for a name that isn't one.
    pub async fn resolve_fallback_by_name(
        &self,
        scientific_name: &str,
        kingdom_hint: Option<&str>,
    ) -> Result<Option<TaxonRow>, ResolveError> {
        let Some(m) = self
            .upstream
            .match_name_fallback(scientific_name, kingdom_hint)
            .await?
        else {
            return Ok(None);
        };
        let target_key = m.target_key;
        self.cache.upsert_many(&m.rows).await?;
        Ok(m.rows.into_iter().find(|r| r.taxon_key == target_key))
    }

    /// Resolve by taxon key. A key from another source than the upstream's
    /// resolves to `None`, even if a row for it is cached, so one pass never
    /// mixes checklists.
    pub async fn resolve_by_key(
        &self,
        taxon_key: &TaxonKey,
    ) -> Result<Option<TaxonRow>, ResolveError> {
        if taxon_key.source() != Some(self.upstream.source()) {
            return Ok(None);
        }
        if let Some(row) = self.cache.get_by_key(taxon_key).await? {
            return Ok(Some(row));
        }
        let Some(m) = self.upstream.get_by_key(taxon_key).await? else {
            return Ok(None);
        };
        let target_key = m.target_key;
        self.cache.upsert_many(&m.rows).await?;
        Ok(m.rows.into_iter().find(|r| r.taxon_key == target_key))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;
    use std::sync::Mutex;

    fn make_row(taxon_key: i64, name: &str, kingdom: Option<&str>, status: &str) -> TaxonRow {
        TaxonRow {
            taxon_key: TaxonKey::gbif(taxon_key),
            scientific_name: name.to_string(),
            authorship: None,
            rank: "species".to_string(),
            status: status.to_string(),
            accepted_taxon_key: Some(TaxonKey::gbif(taxon_key)),
            parent_key: None,
            kingdom: kingdom.map(str::to_string),
            kingdom_key: None,
            phylum: None,
            phylum_key: None,
            class: None,
            class_key: None,
            order_: None,
            order_key: None,
            family: None,
            family_key: None,
            genus: None,
            genus_key: None,
            species: None,
            species_key: None,
            vernacular_name: None,
            extinct: None,
            fetched_at: Utc::now(),
            source: crate::taxon_key::GBIF.to_string(),
        }
    }

    #[derive(Default)]
    struct FakeCache {
        rows: Mutex<Vec<TaxonRow>>,
        upsert_calls: Mutex<u32>,
        lookup_calls: Mutex<u32>,
    }

    impl FakeCache {
        fn seeded(rows: Vec<TaxonRow>) -> Self {
            Self {
                rows: Mutex::new(rows),
                ..Default::default()
            }
        }

        fn upserts(&self) -> u32 {
            *self.upsert_calls.lock().unwrap()
        }

        fn lookups(&self) -> u32 {
            *self.lookup_calls.lock().unwrap()
        }
    }

    impl TaxonomyCache for FakeCache {
        async fn get_by_name(
            &self,
            name: &str,
            kingdom_hint: Option<&str>,
            source: &str,
        ) -> Result<Option<TaxonRow>, sqlx::Error> {
            *self.lookup_calls.lock().unwrap() += 1;
            let rows = self.rows.lock().unwrap();
            // Mirror the real query's preference for ACCEPTED then lowest key.
            let mut matches: Vec<&TaxonRow> = rows
                .iter()
                .filter(|r| r.scientific_name.eq_ignore_ascii_case(name))
                .filter(|r| r.source == source)
                .filter(|r| match kingdom_hint {
                    Some(k) => r.kingdom.as_deref() == Some(k),
                    None => true,
                })
                .collect();
            matches.sort_by_key(|r| {
                let key = r.taxon_key.as_str();
                (r.status != "ACCEPTED", key.len(), key.to_string())
            });
            Ok(matches.into_iter().next().cloned())
        }

        async fn get_by_key(&self, taxon_key: &TaxonKey) -> Result<Option<TaxonRow>, sqlx::Error> {
            *self.lookup_calls.lock().unwrap() += 1;
            let rows = self.rows.lock().unwrap();
            Ok(rows.iter().find(|r| &r.taxon_key == taxon_key).cloned())
        }

        async fn upsert_many(&self, rows: &[TaxonRow]) -> Result<(), sqlx::Error> {
            *self.upsert_calls.lock().unwrap() += 1;
            let mut store = self.rows.lock().unwrap();
            for incoming in rows {
                if let Some(existing) = store.iter_mut().find(|r| r.taxon_key == incoming.taxon_key)
                {
                    *existing = incoming.clone();
                } else {
                    store.push(incoming.clone());
                }
            }
            Ok(())
        }
    }

    #[derive(Default)]
    struct FakeUpstream {
        by_name: std::collections::HashMap<String, UpstreamMatch>,
        fallback_by_name: std::collections::HashMap<String, UpstreamMatch>,
        by_key: std::collections::HashMap<TaxonKey, UpstreamMatch>,
        name_calls: Mutex<u32>,
        key_calls: Mutex<u32>,
        upstream_error: Option<String>,
    }

    impl FakeUpstream {
        fn name_calls(&self) -> u32 {
            *self.name_calls.lock().unwrap()
        }
    }

    impl TaxonomyUpstream for FakeUpstream {
        fn source(&self) -> &'static str {
            crate::taxon_key::GBIF
        }

        async fn match_name(
            &self,
            name: &str,
            _kingdom_hint: Option<&str>,
        ) -> Result<Option<UpstreamMatch>, ResolveError> {
            *self.name_calls.lock().unwrap() += 1;
            if let Some(err) = &self.upstream_error {
                return Err(ResolveError::Upstream(err.clone()));
            }
            Ok(self.by_name.get(&name.to_lowercase()).cloned())
        }

        async fn match_name_fallback(
            &self,
            name: &str,
            _kingdom_hint: Option<&str>,
        ) -> Result<Option<UpstreamMatch>, ResolveError> {
            *self.name_calls.lock().unwrap() += 1;
            if let Some(err) = &self.upstream_error {
                return Err(ResolveError::Upstream(err.clone()));
            }
            Ok(self.fallback_by_name.get(&name.to_lowercase()).cloned())
        }

        async fn get_by_key(
            &self,
            taxon_key: &TaxonKey,
        ) -> Result<Option<UpstreamMatch>, ResolveError> {
            *self.key_calls.lock().unwrap() += 1;
            if let Some(err) = &self.upstream_error {
                return Err(ResolveError::Upstream(err.clone()));
            }
            Ok(self.by_key.get(taxon_key).cloned())
        }
    }

    #[tokio::test]
    async fn cache_hit_skips_upstream() {
        let cache = FakeCache::seeded(vec![make_row(
            1,
            "Quercus alba",
            Some("Plantae"),
            "ACCEPTED",
        )]);
        let upstream = FakeUpstream::default();
        let resolver = Resolver::new(&cache, &upstream);

        let row = resolver
            .resolve_by_name("Quercus alba", Some("Plantae"))
            .await
            .unwrap()
            .unwrap();

        assert_eq!(row.taxon_key, TaxonKey::gbif(1));
        assert_eq!(upstream.name_calls(), 0);
        assert_eq!(cache.upserts(), 0);
    }

    #[tokio::test]
    async fn cache_miss_writes_through() {
        let cache = FakeCache::default();
        let mut upstream = FakeUpstream::default();
        let target = make_row(1, "Quercus alba", Some("Plantae"), "ACCEPTED");
        let ancestor = make_row(0, "Plantae", None, "ACCEPTED");
        upstream.by_name.insert(
            "quercus alba".to_string(),
            UpstreamMatch {
                target_key: TaxonKey::gbif(1),
                rows: vec![target.clone(), ancestor.clone()],
            },
        );
        let resolver = Resolver::new(&cache, &upstream);

        let row = resolver
            .resolve_by_name("Quercus alba", Some("Plantae"))
            .await
            .unwrap()
            .unwrap();

        assert_eq!(row.taxon_key, TaxonKey::gbif(1));
        // Ancestor written too so subsequent rank filters hit the cache.
        assert_eq!(cache.rows.lock().unwrap().len(), 2);
        assert_eq!(upstream.name_calls(), 1);
        assert_eq!(cache.upserts(), 1);
    }

    #[tokio::test]
    async fn second_lookup_after_miss_skips_upstream() {
        let cache = FakeCache::default();
        let mut upstream = FakeUpstream::default();
        upstream.by_name.insert(
            "quercus alba".to_string(),
            UpstreamMatch {
                target_key: TaxonKey::gbif(1),
                rows: vec![make_row(1, "Quercus alba", Some("Plantae"), "ACCEPTED")],
            },
        );
        let resolver = Resolver::new(&cache, &upstream);

        resolver
            .resolve_by_name("Quercus alba", Some("Plantae"))
            .await
            .unwrap();
        resolver
            .resolve_by_name("Quercus alba", Some("Plantae"))
            .await
            .unwrap();

        assert_eq!(upstream.name_calls(), 1);
        assert_eq!(cache.upserts(), 1);
        assert_eq!(cache.lookups(), 2);
    }

    #[tokio::test]
    async fn no_kingdom_skips_the_cache() {
        // Only the tree genus is cached; the upstream finds the name ambiguous
        // without a kingdom. The cached homonym must not answer for it.
        let mut trees = make_row(7, "Anisoptera", Some("Plantae"), "ACCEPTED");
        trees.rank = "genus".to_string();
        let cache = FakeCache::seeded(vec![trees]);
        let upstream = FakeUpstream::default();
        let resolver = Resolver::new(&cache, &upstream);

        let row = resolver.resolve_by_name("Anisoptera", None).await.unwrap();

        assert!(row.is_none());
        assert_eq!(cache.lookups(), 0);
        assert_eq!(upstream.name_calls(), 1);

        // With the kingdom, the cached reading is still the answer.
        let row = resolver
            .resolve_by_name("Anisoptera", Some("Plantae"))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(row.taxon_key, TaxonKey::gbif(7));
        assert_eq!(upstream.name_calls(), 1);
    }

    #[tokio::test]
    async fn upstream_no_match_returns_none() {
        let cache = FakeCache::default();
        let upstream = FakeUpstream::default();
        let resolver = Resolver::new(&cache, &upstream);

        let result = resolver.resolve_by_name("Nonexistens fakeii", None).await;

        assert!(matches!(result, Ok(None)));
        assert_eq!(upstream.name_calls(), 1);
        assert_eq!(cache.upserts(), 0);
    }

    #[tokio::test]
    async fn fallback_lookup_writes_through_the_ancestor() {
        let cache = FakeCache::default();
        let mut genus = make_row(4359855, "Bermudella", Some("Animalia"), "SYNONYM");
        genus.rank = "genus".to_string();
        let mut upstream = FakeUpstream::default();
        upstream.fallback_by_name.insert(
            "bermudella angelensis".to_string(),
            UpstreamMatch {
                target_key: TaxonKey::gbif(4359855),
                rows: vec![genus],
            },
        );
        let resolver = Resolver::new(&cache, &upstream);

        // The plain lookup has no match for the species ...
        assert!(resolver
            .resolve_by_name("Bermudella angelensis", None)
            .await
            .unwrap()
            .is_none());
        // ... and the fallback lookup returns and caches the genus.
        let row = resolver
            .resolve_fallback_by_name("Bermudella angelensis", None)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(row.taxon_key, TaxonKey::gbif(4359855));
        assert_eq!(cache.rows.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn cached_rows_from_another_source_are_not_answers() {
        // The GBIF Backbone's snail genus is cached, but this upstream serves
        // a different source, so the name goes to the upstream instead.
        let mut snail = make_row(6104825, "Oniscidea", Some("Animalia"), "ACCEPTED");
        snail.source = "col".to_string();
        let cache = FakeCache::seeded(vec![snail]);
        let upstream = FakeUpstream::default();
        let resolver = Resolver::new(&cache, &upstream);

        let row = resolver
            .resolve_by_name("Oniscidea", Some("Animalia"))
            .await
            .unwrap();

        assert!(row.is_none());
        assert_eq!(upstream.name_calls(), 1);
    }

    #[tokio::test]
    async fn keys_from_another_source_resolve_to_none() {
        let mut row = make_row(42, "Foo bar", None, "ACCEPTED");
        row.taxon_key = TaxonKey::col("7NFHZ");
        let cache = FakeCache::seeded(vec![row]);
        let upstream = FakeUpstream::default();
        let resolver = Resolver::new(&cache, &upstream);

        let row = resolver
            .resolve_by_key(&TaxonKey::col("7NFHZ"))
            .await
            .unwrap();

        assert!(row.is_none());
        assert_eq!(cache.lookups(), 0);
        assert_eq!(*upstream.key_calls.lock().unwrap(), 0);
    }

    #[tokio::test]
    async fn resolve_by_key_cache_hit() {
        let cache = FakeCache::seeded(vec![make_row(42, "Foo bar", None, "ACCEPTED")]);
        let upstream = FakeUpstream::default();
        let resolver = Resolver::new(&cache, &upstream);

        let row = resolver
            .resolve_by_key(&TaxonKey::gbif(42))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(row.taxon_key, TaxonKey::gbif(42));
        assert_eq!(upstream.name_calls(), 0);
    }

    #[tokio::test]
    async fn synonym_returns_synonym_row_with_accepted_pointer() {
        // Cache contains both an accepted taxon and one of its synonyms; a
        // by-name lookup of the synonym should return the synonym row, with
        // accepted_taxon_key pointing at the accepted record. Callers that
        // want the accepted taxon recurse via resolve_by_key.
        let mut accepted = make_row(1, "Quercus robur", Some("Plantae"), "ACCEPTED");
        accepted.accepted_taxon_key = Some(TaxonKey::gbif(1));
        let mut synonym = make_row(2, "Quercus pedunculata", Some("Plantae"), "SYNONYM");
        synonym.accepted_taxon_key = Some(TaxonKey::gbif(1));

        let cache = FakeCache::seeded(vec![accepted, synonym]);
        let upstream = FakeUpstream::default();
        let resolver = Resolver::new(&cache, &upstream);

        let row = resolver
            .resolve_by_name("Quercus pedunculata", Some("Plantae"))
            .await
            .unwrap()
            .unwrap();

        assert_eq!(row.taxon_key, TaxonKey::gbif(2));
        assert_eq!(row.status, "SYNONYM");
        assert_eq!(row.accepted_taxon_key, Some(TaxonKey::gbif(1)));
    }

    #[tokio::test]
    async fn upstream_error_propagates() {
        let cache = FakeCache::default();
        let upstream = FakeUpstream {
            upstream_error: Some("boom".into()),
            ..Default::default()
        };
        let resolver = Resolver::new(&cache, &upstream);

        let result = resolver.resolve_by_name("Quercus alba", None).await;

        assert!(matches!(result, Err(ResolveError::Upstream(_))));
        assert_eq!(cache.upserts(), 0);
    }
}
