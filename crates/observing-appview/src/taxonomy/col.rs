//! Catalogue of Life taxonomy client, used when `TAXONOMY_SOURCE=col`.
//!
//! The same app-shaped surface as [`super::GbifClient`] (search, validate,
//! taxon detail, children) over the COL eXtended Release through
//! ChecklistBank ([`observing_taxonomy_col::api`]). Taxon ids are `col:<id>`
//! and records get [`col_taxon_uri`]s as their `taxonID`.
//!
//! COL has no photos and lists vernacular names alphabetically without
//! marking a preferred one, so photos and common names come from Wikidata
//! items carrying the taxon's COL id (P10585), falling back to an English
//! vernacular name only when COL's choice is unambiguous. Conservation
//! status is filled in by [`crate::taxonomy_client::TaxonomyClient`] from
//! GBIF, which carries IUCN categories.

use super::gbif::{build_taxon_path, is_infraspecific_rank, NameMatch};
use super::wikidata::WikidataClient;
use crate::taxonomy_client::{
    ChildrenPage, TaxonAncestor, TaxonDetail, TaxonResult, ValidateResponse,
};
use moka::future::Cache;
use observing_db::taxon_key;
use observing_db::taxon_uri::col_taxon_uri;
use observing_taxonomy_col::api::{
    self, ApiError, ChecklistBank, MatchedUsage, RankedUsage, SearchHit, TreeNode, VernacularName,
};
use std::collections::HashMap;
use std::time::Duration;
use tracing::warn;
use wikidata_client::TaxonEntity;

/// The ranks `TaxonResult` has fields for.
const RANK_FIELDS: [&str; 7] = [
    "kingdom", "phylum", "class", "order", "family", "genus", "species",
];

/// Most search hits fetched to re-rank; ChecklistBank's own order is poor.
const MAX_SEARCH_FETCH: u32 = 50;

pub struct ColClient {
    api: ChecklistBank,
    /// `None` in tests, which mustn't reach the live Wikidata.
    wikidata: Option<WikidataClient>,
    cache: Cache<String, CachedValue>,
}

#[derive(Clone)]
enum CachedValue {
    SearchResults(Vec<TaxonResult>),
    TaxonDetail(Option<Box<TaxonDetail>>),
    Children(ChildrenPage),
    Match(Option<Box<api::NameMatch>>),
}

impl ColClient {
    const CACHE_TTL_MINS: u64 = 30;

    pub fn new() -> Self {
        Self::with_base_url(api::CHECKLISTBANK_BASE_URL)
    }

    /// A client pointed at an arbitrary ChecklistBank base URL, for tests.
    pub fn with_base_url(base_url: &str) -> Self {
        Self {
            api: ChecklistBank::with_base_url(base_url),
            wikidata: Some(WikidataClient::new()),
            cache: Cache::builder()
                .max_capacity(10_000)
                .time_to_live(Duration::from_secs(Self::CACHE_TTL_MINS * 60))
                .build(),
        }
    }

    #[cfg(test)]
    fn without_wikidata(mut self) -> Self {
        self.wikidata = None;
        self
    }

    /// Wikidata items for COL ids; empty without a Wikidata client.
    async fn wikidata_taxa(&self, ids: &[&str], width: u32) -> HashMap<String, TaxonEntity> {
        match &self.wikidata {
            Some(w) => w.get_taxa_for_col_ids(ids, width).await,
            None => HashMap::new(),
        }
    }

    /// `match/nameusage`, cached. Errors aren't cached.
    async fn match_name(
        &self,
        name: &str,
        kingdom: Option<&str>,
    ) -> Result<Option<api::NameMatch>, ApiError> {
        let cache_key = format!(
            "match:{}:{}",
            name.to_lowercase(),
            kingdom.unwrap_or("").to_lowercase()
        );
        if let Some(CachedValue::Match(m)) = self.cache.get(&cache_key).await {
            return Ok(m.map(|m| *m));
        }
        let m = self.api.match_name(name, kingdom).await?;
        self.cache
            .insert(cache_key, CachedValue::Match(m.clone().map(Box::new)))
            .await;
        Ok(m)
    }

    /// Search COL by scientific and vernacular name prefixes.
    pub async fn search(&self, query: &str, limit: u32) -> Vec<TaxonResult> {
        let cache_key = format!("search:{}:{}", query.to_lowercase(), limit);
        if let Some(CachedValue::SearchResults(results)) = self.cache.get(&cache_key).await {
            return results;
        }
        let fetch = limit.saturating_mul(3).clamp(limit, MAX_SEARCH_FETCH);
        let hits = match self.api.search(query, fetch).await {
            Ok(hits) => hits,
            Err(e) => {
                warn!(query = %query, error = %e, "COL search failed");
                return vec![];
            }
        };
        let mut results = rank_search_hits(query, &hits);
        results.truncate(limit as usize);

        let ids: Vec<&str> = results.iter().map(|r| r.id.as_str()).collect();
        let entities = self.wikidata_taxa(&ids, 100).await;
        let results: Vec<TaxonResult> = results
            .into_iter()
            .map(|r| {
                let entity = entities.get(&r.id);
                let common_name = common_name(entity, r.vernacular_names.iter().copied())
                    .or_else(|| search_vernacular(query, &r.vernacular_names));
                TaxonResult {
                    common_name,
                    photo_url: entity.and_then(|e| e.image.clone()),
                    ..r.taxon
                }
            })
            .collect();

        self.cache
            .insert(cache_key, CachedValue::SearchResults(results.clone()))
            .await;
        results
    }

    /// Validate a scientific name. A synonym validates as its accepted
    /// taxon, which is what gets stored.
    pub async fn validate(&self, name: &str, kingdom_hint: Option<&str>) -> ValidateResponse {
        let invalid = |suggestions| ValidateResponse {
            valid: false,
            matched_name: None,
            taxon: None,
            suggestions: Some(suggestions),
        };
        let m = match self.match_name(name, kingdom_hint).await {
            Ok(Some(m)) => m,
            Ok(None) => return invalid(vec![]),
            Err(e) => {
                warn!(name = %name, error = %e, "COL match failed");
                return invalid(vec![]);
            }
        };
        let Some(usage) = &m.usage else {
            return invalid(vec![]);
        };
        let (target, chain) = accepted_chain(usage);
        let taxon = result_from_chain(&target, &chain);
        if m.is_exact() {
            ValidateResponse {
                valid: true,
                matched_name: Some(target.name.clone()),
                taxon: Some(taxon),
                suggestions: None,
            }
        } else {
            invalid(vec![taxon])
        }
    }

    /// Taxon detail by `col:<id>` (or a bare COL id). A synonym's id gives
    /// its accepted taxon.
    pub async fn get_by_id(&self, taxon_id: &str) -> Result<Option<TaxonDetail>, ApiError> {
        let id = taxon_id
            .strip_prefix(&format!("{}:", taxon_key::COL))
            .unwrap_or(taxon_id);
        let cache_key = format!("detail:{id}");
        if let Some(CachedValue::TaxonDetail(detail)) = self.cache.get(&cache_key).await {
            return Ok(detail.map(|d| *d));
        }
        let detail = self.fetch_detail(id).await?;
        self.cache
            .insert(
                cache_key,
                CachedValue::TaxonDetail(detail.clone().map(Box::new)),
            )
            .await;
        Ok(detail)
    }

    async fn fetch_detail(&self, id: &str) -> Result<Option<TaxonDetail>, ApiError> {
        let taxon = match self.api.taxon(id).await? {
            Some(taxon) => taxon,
            None => {
                // Not an accepted taxon: a synonym, or nothing.
                let accepted = self
                    .api
                    .name_usage(id)
                    .await?
                    .and_then(|u| u.accepted)
                    .map(|a| a.id);
                match accepted {
                    Some(accepted) => match self.api.taxon(&accepted).await? {
                        Some(taxon) => taxon,
                        None => return Ok(None),
                    },
                    None => return Ok(None),
                }
            }
        };
        let id = taxon.id.as_str();
        let ids = [id];
        let (classification, children, vernacular, entities) = tokio::join!(
            self.api.classification(id),
            self.api.children(id, 20),
            self.api.vernacular_names(id),
            self.wikidata_taxa(&ids, 600),
        );
        let classification = classification?;
        let vernacular = vernacular.unwrap_or_else(|e| {
            warn!(id, error = %e, "COL vernacular names lookup failed");
            vec![]
        });
        let entity = entities.get(id);

        let me = RankedUsage {
            id: taxon.id.clone(),
            name: taxon.name.scientific_name.clone(),
            authorship: taxon.name.authorship.clone(),
            rank: taxon.name.rank.clone(),
        };
        let mut chain = classification.clone();
        chain.push(me.clone());
        let base = result_from_chain(&me, &chain);
        let kingdom = base.kingdom.clone();

        let ancestors = classification
            .iter()
            .filter_map(|a| {
                let rank = a.rank.as_deref().filter(|r| RANK_FIELDS.contains(r))?;
                Some(TaxonAncestor {
                    id: build_taxon_path(&a.name, rank, kingdom.as_deref()),
                    name: a.name.clone(),
                    rank: rank.to_string(),
                })
            })
            .collect();
        let children = children
            .unwrap_or_else(|e| {
                warn!(id, error = %e, "COL children lookup failed");
                vec![]
            })
            .iter()
            .filter(|c| c.status.as_deref().is_none_or(|s| s == "accepted"))
            .map(|c| child_result(c, &chain))
            .collect();

        let common_name =
            common_name(entity, &vernacular).or_else(|| sole_english_name(&vernacular));

        Ok(Some(TaxonDetail {
            id: base.id,
            taxon_id: base.taxon_id,
            scientific_name: base.scientific_name,
            common_name,
            photo_url: entity.and_then(|e| e.image.clone()),
            rank: base.rank,
            kingdom: base.kingdom,
            phylum: base.phylum,
            class: base.class,
            order: base.order,
            family: base.family,
            genus: base.genus,
            species: base.species,
            source: taxon_key::COL.to_string(),
            conservation_status: None,
            description: None,
            wikidata_id: None,
            ancestors,
            children,
            num_descendants: None,
            extinct: taxon.extinct,
            descriptions: None,
            references: None,
            media: None,
            // gbif.org shows the COL eXtended Release under its own ids.
            gbif_url: Some(format!("https://www.gbif.org/taxon/{id}")),
            wikidata_url: entity.map(|e| e.entity_url.clone()),
        }))
    }

    /// Taxon detail by scientific name, through `match/nameusage`.
    pub async fn get_by_name(
        &self,
        scientific_name: &str,
        kingdom: Option<&str>,
    ) -> Result<Option<TaxonDetail>, ApiError> {
        let m = self.match_name(scientific_name, kingdom).await?;
        match m.as_ref().and_then(api::NameMatch::direct) {
            Some(usage) => self.get_by_id(&usage.id).await,
            None => Ok(None),
        }
    }

    /// Taxon detail for a scientific name COL matches exactly, or but for
    /// authorship or spelling variants: never a fuzzy match or an ancestor.
    pub async fn get_by_exact_name(
        &self,
        scientific_name: &str,
        kingdom: Option<&str>,
    ) -> Result<Option<TaxonDetail>, ApiError> {
        let m = self.match_name(scientific_name, kingdom).await?;
        match m
            .as_ref()
            .filter(|m| m.is_exact())
            .and_then(|m| m.usage.as_ref())
        {
            Some(usage) => self.get_by_id(&usage.id).await,
            None => Ok(None),
        }
    }

    /// A page of the children of the taxon a scientific name matches.
    pub async fn get_children_by_name(
        &self,
        scientific_name: &str,
        kingdom: Option<&str>,
        offset: u32,
        limit: u32,
    ) -> Result<ChildrenPage, ApiError> {
        let m = self.match_name(scientific_name, kingdom).await?;
        let Some(usage) = m.as_ref().and_then(api::NameMatch::direct) else {
            return Ok(ChildrenPage::default());
        };
        let (target, chain) = accepted_chain(usage);
        let cache_key = format!("children:{}:{offset}:{limit}", target.id);
        if let Some(CachedValue::Children(page)) = self.cache.get(&cache_key).await {
            return Ok(page);
        }
        let (nodes, has_more) = self.api.children_page(&target.id, offset, limit).await?;
        let page = ChildrenPage {
            children: nodes
                .iter()
                .filter(|c| c.status.as_deref().is_none_or(|s| s == "accepted"))
                .map(|c| child_result(c, &chain))
                .collect(),
            has_more,
        };
        self.cache
            .insert(cache_key, CachedValue::Children(page.clone()))
            .await;
        Ok(page)
    }
}

impl Default for ColClient {
    fn default() -> Self {
        Self::new()
    }
}

/// The accepted taxon of a matched usage and its root-first classification
/// ending in it. A synonym's classification starts at its accepted taxon.
fn accepted_chain(usage: &MatchedUsage) -> (RankedUsage, Vec<RankedUsage>) {
    let is_synonym = matches!(
        usage.status.as_deref(),
        Some("synonym" | "ambiguous synonym" | "misapplied")
    );
    let chain = usage.root_first();
    match chain.last() {
        Some(accepted) if is_synonym => (accepted.clone(), chain),
        _ => {
            let me = RankedUsage {
                id: usage.id.clone(),
                name: usage.name.clone(),
                authorship: usage.authorship.clone(),
                rank: usage.rank.clone(),
            };
            let mut chain = chain;
            chain.push(me.clone());
            (me, chain)
        }
    }
}

/// A result for `target`, the last of its root-first `chain`, with the rank
/// fields filled from the chain.
fn result_from_chain(target: &RankedUsage, chain: &[RankedUsage]) -> TaxonResult {
    let at = |rank: &str| {
        chain
            .iter()
            .find(|u| u.rank.as_deref() == Some(rank))
            .map(|u| u.name.clone())
    };
    let rank = target
        .rank
        .as_deref()
        .map(str::to_lowercase)
        .unwrap_or_else(|| "unknown".to_string());
    let kingdom = at("kingdom");
    TaxonResult {
        id: build_taxon_path(&target.name, &rank, kingdom.as_deref()),
        taxon_id: Some(col_taxon_uri(&target.id)),
        scientific_name: target.name.clone(),
        common_name: None,
        photo_url: None,
        rank,
        kingdom,
        phylum: at("phylum"),
        class: at("class"),
        order: at("order"),
        family: at("family"),
        genus: at("genus"),
        species: at("species"),
        source: taxon_key::COL.to_string(),
        conservation_status: None,
        matched_synonym: None,
    }
}

/// A child in the tree under `parent_chain`, which ends at its parent.
fn child_result(child: &TreeNode, parent_chain: &[RankedUsage]) -> TaxonResult {
    let me = RankedUsage {
        id: child.id.clone(),
        name: child.name.clone(),
        authorship: child.authorship.clone(),
        rank: child.rank.clone(),
    };
    let mut chain = parent_chain.to_vec();
    chain.push(me.clone());
    result_from_chain(&me, &chain)
}

/// A search result before Wikidata enrichment, with the accepted taxon's
/// vernacular names from its hits.
struct RankedResult<'a> {
    id: String,
    taxon: TaxonResult,
    vernacular_names: Vec<&'a VernacularName>,
}

/// One accepted taxon gathered from the hits naming it.
struct Group<'a> {
    target: RankedUsage,
    chain: Vec<RankedUsage>,
    /// How well its own names (from its own hit, or its scientific name)
    /// match.
    own_match: NameMatch,
    best_synonym: Option<(NameMatch, &'a str)>,
    vernacular_names: Vec<&'a VernacularName>,
}

/// Search hits as accepted taxa, ranked (as for the GBIF search, #1026).
///
/// A synonym stands for its accepted taxon, and each accepted taxon is
/// listed once, where it or its first synonym came. Taxa are ranked by
/// [`NameMatch`] against their scientific and vernacular names and those of
/// their synonyms, infraspecific taxa after the rest; the sort is stable,
/// so ChecklistBank's order breaks ties. A synonym that matched better than
/// its taxon's own names becomes the taxon's `matched_synonym`.
fn rank_search_hits<'a>(query: &str, hits: &'a [SearchHit]) -> Vec<RankedResult<'a>> {
    let mut groups: Vec<Group<'a>> = Vec::new();
    let mut index: HashMap<String, usize> = HashMap::new();
    for hit in hits {
        let names = std::iter::once(hit.usage.name.scientific_name.as_str())
            .chain(hit.vernacular_names.iter().map(|v| v.name.as_str()));
        let hit_match = NameMatch::of(query, names);
        let synonym = hit.usage.is_synonym();
        // A synonym's classification ends with its accepted taxon, then
        // itself; an accepted usage's ends with itself.
        let chain: Vec<RankedUsage> = if synonym {
            match hit.classification.split_last() {
                Some((_, rest)) if !rest.is_empty() => rest.to_vec(),
                _ => continue,
            }
        } else if hit.classification.is_empty() {
            vec![RankedUsage {
                id: hit.usage.id.clone(),
                name: hit.usage.name.scientific_name.clone(),
                authorship: hit.usage.name.authorship.clone(),
                rank: hit.usage.name.rank.clone(),
            }]
        } else {
            hit.classification.clone()
        };
        let Some(target) = chain.last().cloned() else {
            continue;
        };
        let i = *index.entry(target.id.clone()).or_insert_with(|| {
            groups.push(Group {
                own_match: NameMatch::of(query, [target.name.as_str()]),
                target,
                chain,
                best_synonym: None,
                vernacular_names: vec![],
            });
            groups.len() - 1
        });
        let group = &mut groups[i];
        if synonym {
            let name = hit.usage.name.scientific_name.as_str();
            if group.best_synonym.is_none_or(|(m, _)| hit_match < m) {
                group.best_synonym = Some((hit_match, name));
            }
        } else {
            group.own_match = group.own_match.min(hit_match);
            group.vernacular_names.extend(&hit.vernacular_names);
        }
    }

    let mut ranked: Vec<(RankedResult<'a>, NameMatch)> = groups
        .into_iter()
        .map(|g| {
            let synonym_match = g.best_synonym.map(|(m, _)| m);
            let name_match = synonym_match.map_or(g.own_match, |m| g.own_match.min(m));
            let matched_synonym = g
                .best_synonym
                .filter(|(m, _)| *m < g.own_match)
                .map(|(_, name)| name.to_string());
            let taxon = TaxonResult {
                matched_synonym,
                ..result_from_chain(&g.target, &g.chain)
            };
            (
                RankedResult {
                    id: g.target.id,
                    taxon,
                    vernacular_names: g.vernacular_names,
                },
                name_match,
            )
        })
        .collect();
    ranked.sort_by_key(|(r, m)| (*m, is_infraspecific_rank(&r.taxon.rank)));
    ranked.into_iter().map(|(r, _)| r).collect()
}

/// Wikidata's common name for a taxon: its English label when that isn't
/// just the taxon name, else one of its common names (P1843) that COL lists
/// in English too, else [`TaxonEntity::common_name`]'s pick. Wikidata's
/// common names come unordered, so agreeing with COL beats alphabetical
/// order ("woodlice" over "sow bug" for Oniscidea).
fn common_name<'a>(
    entity: Option<&TaxonEntity>,
    col_names: impl IntoIterator<Item = &'a VernacularName>,
) -> Option<String> {
    let entity = entity?;
    let label_is_name = match (&entity.label, &entity.taxon_name) {
        (Some(label), Some(name)) => label.eq_ignore_ascii_case(name),
        (label, _) => label.is_none(),
    };
    if label_is_name {
        let english: Vec<&VernacularName> =
            col_names.into_iter().filter(|v| is_english(v)).collect();
        let mut shared: Vec<&String> = entity
            .common_names
            .iter()
            .filter(|n| english.iter().any(|v| v.name.eq_ignore_ascii_case(n)))
            .collect();
        shared.sort_by_key(|n| n.to_lowercase());
        if let Some(name) = shared.first() {
            return Some(capitalize(name));
        }
    }
    entity.common_name()
}

fn capitalize(s: &str) -> String {
    let mut chars = s.chars();
    chars
        .next()
        .map(|c| c.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}

fn is_english(v: &VernacularName) -> bool {
    matches!(v.language.as_deref(), Some("eng" | "en"))
}

/// The English vernacular name, when COL has only one (ignoring case).
fn sole_english_name<'a>(names: impl IntoIterator<Item = &'a VernacularName>) -> Option<String> {
    let mut english = names.into_iter().filter(|v| is_english(v));
    let first = english.next()?;
    english
        .all(|v| v.name.eq_ignore_ascii_case(&first.name))
        .then(|| first.name.clone())
}

/// A common name for a search result without one from Wikidata: an English
/// vernacular name that contains the query, else the sole English one.
fn search_vernacular(query: &str, names: &[&VernacularName]) -> Option<String> {
    let q = query.trim().to_lowercase();
    names
        .iter()
        .filter(|v| is_english(v))
        .find(|v| !q.is_empty() && v.name.to_lowercase().contains(&q))
        .map(|v| v.name.clone())
        .or_else(|| sole_english_name(names.iter().copied()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use wiremock::matchers::{method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn ranked(id: &str, name: &str, rank: &str) -> serde_json::Value {
        json!({"id": id, "name": name, "rank": rank})
    }

    fn hit(
        id: &str,
        name: &str,
        rank: &str,
        status: &str,
        classification: Vec<serde_json::Value>,
        vernacular: &[&str],
    ) -> serde_json::Value {
        json!({
            "id": id,
            "classification": classification,
            "usage": {
                "id": id,
                "status": status,
                "name": {"scientificName": name, "rank": rank},
            },
            "vernacularNames": vernacular
                .iter()
                .map(|n| json!({"name": n, "language": "eng"}))
                .collect::<Vec<_>>(),
        })
    }

    fn cougar_chain() -> Vec<serde_json::Value> {
        vec![
            ranked("N", "Animalia", "kingdom"),
            ranked("CH2", "Chordata", "phylum"),
            ranked("6224G", "Mammalia", "class"),
            ranked("VS", "Carnivora", "order"),
            ranked("6DFR", "Felidae", "family"),
            ranked("4QHKL", "Puma", "genus"),
        ]
    }

    fn with(mut chain: Vec<serde_json::Value>, more: serde_json::Value) -> Vec<serde_json::Value> {
        chain.push(more);
        chain
    }

    fn hits(values: Vec<serde_json::Value>) -> Vec<SearchHit> {
        values
            .into_iter()
            .map(|v| serde_json::from_value(v).unwrap())
            .collect()
    }

    #[test]
    fn search_lists_a_synonym_as_its_accepted_taxon_once() {
        let puma = ranked("4QHKG", "Puma concolor", "species");
        let hits = hits(vec![
            hit(
                "5ZLX",
                "Felis concolor",
                "species",
                "synonym",
                with(
                    with(cougar_chain(), puma.clone()),
                    ranked("5ZLX", "Felis concolor", "species"),
                ),
                &[],
            ),
            hit(
                "4QHKG",
                "Puma concolor",
                "species",
                "accepted",
                with(cougar_chain(), puma),
                &["Cougar", "Mountain Lion"],
            ),
        ]);
        let results = rank_search_hits("felis concolor", &hits);
        assert_eq!(results.len(), 1);
        let taxon = &results[0].taxon;
        assert_eq!(taxon.scientific_name, "Puma concolor");
        assert_eq!(
            taxon.taxon_id.as_deref(),
            Some("https://www.catalogueoflife.org/data/taxon/4QHKG")
        );
        assert_eq!(taxon.id, "Animalia/Puma concolor");
        assert_eq!(taxon.family.as_deref(), Some("Felidae"));
        assert_eq!(taxon.species.as_deref(), Some("Puma concolor"));
        assert_eq!(taxon.source, "col");
        assert_eq!(taxon.matched_synonym.as_deref(), Some("Felis concolor"));
    }

    #[test]
    fn search_ranks_exact_name_matches_first_and_subspecies_after_species() {
        let puma = ranked("4QHKG", "Puma concolor", "species");
        let hits = hits(vec![
            hit(
                "SUB",
                "Puma concolor couguar",
                "subspecies",
                "accepted",
                with(
                    with(cougar_chain(), puma.clone()),
                    ranked("SUB", "Puma concolor couguar", "subspecies"),
                ),
                &[],
            ),
            hit(
                "PART",
                "Puma concolorata",
                "species",
                "accepted",
                with(
                    cougar_chain(),
                    ranked("PART", "Puma concolorata", "species"),
                ),
                &[],
            ),
            hit(
                "4QHKG",
                "Puma concolor",
                "species",
                "accepted",
                with(cougar_chain(), puma),
                &[],
            ),
        ]);
        let names: Vec<_> = rank_search_hits("puma concolor", &hits)
            .into_iter()
            .map(|r| r.taxon.scientific_name)
            .collect();
        assert_eq!(
            names,
            ["Puma concolor", "Puma concolorata", "Puma concolor couguar"]
        );
    }

    #[test]
    fn a_vernacular_name_counts_as_an_exact_match() {
        let hits = hits(vec![
            hit(
                "X",
                "Pumatia cougarensis",
                "species",
                "accepted",
                vec![ranked("X", "Pumatia cougarensis", "species")],
                &[],
            ),
            hit(
                "4QHKG",
                "Puma concolor",
                "species",
                "accepted",
                with(cougar_chain(), ranked("4QHKG", "Puma concolor", "species")),
                &["Cougar"],
            ),
        ]);
        let results = rank_search_hits("cougar", &hits);
        assert_eq!(results[0].taxon.scientific_name, "Puma concolor");
        assert_eq!(
            search_vernacular("cougar", &results[0].vernacular_names).as_deref(),
            Some("Cougar")
        );
    }

    fn vn(name: &str, language: &str) -> VernacularName {
        VernacularName {
            name: name.to_string(),
            language: Some(language.to_string()),
        }
    }

    fn entity(label: &str, taxon_name: &str, common_names: &[&str]) -> TaxonEntity {
        TaxonEntity {
            entity_url: "https://www.wikidata.org/wiki/Q1".to_string(),
            label: Some(label.to_string()),
            taxon_name: Some(taxon_name.to_string()),
            common_names: common_names.iter().map(|n| n.to_string()).collect(),
            image: None,
        }
    }

    #[test]
    fn a_wikidata_common_name_col_shares_beats_alphabetical_order() {
        let oniscidea = entity("Oniscidea", "Oniscidea", &["sow bug", "woodlice"]);
        assert_eq!(
            common_name(Some(&oniscidea), &[vn("woodlice", "eng")]).as_deref(),
            Some("Woodlice")
        );
        assert_eq!(
            common_name(Some(&oniscidea), &[vn("Asseln", "deu")]).as_deref(),
            Some("Sow bug")
        );
        let cougar = entity("cougar", "Puma concolor", &["mountain lion"]);
        assert_eq!(
            common_name(Some(&cougar), &[vn("Mountain Lion", "eng")]).as_deref(),
            Some("Cougar")
        );
        assert_eq!(common_name(None, &[vn("woodlice", "eng")]), None);
    }

    #[test]
    fn only_an_unambiguous_english_name_is_used() {
        assert_eq!(
            sole_english_name(&[vn("woodlice", "eng"), vn("Asseln", "deu")]).as_deref(),
            Some("woodlice")
        );
        assert_eq!(
            sole_english_name(&[vn("American Lion", "eng"), vn("Cougar", "eng")]),
            None
        );
        assert_eq!(sole_english_name(&[vn("Asseln", "deu")]), None);
    }

    #[test]
    fn a_matched_synonym_is_the_accepted_taxon_with_its_classification() {
        let usage: MatchedUsage = serde_json::from_value(json!({
            "id": "5ZLX",
            "name": "Felis concolor",
            "status": "synonym",
            "rank": "species",
            "classification": [
                ranked("4QHKG", "Puma concolor", "species"),
                ranked("4QHKL", "Puma", "genus"),
                ranked("N", "Animalia", "kingdom"),
            ],
        }))
        .unwrap();
        let (target, chain) = accepted_chain(&usage);
        assert_eq!(target.id, "4QHKG");
        assert_eq!(chain.first().map(|u| u.name.as_str()), Some("Animalia"));
        let taxon = result_from_chain(&target, &chain);
        assert_eq!(taxon.genus.as_deref(), Some("Puma"));
        assert_eq!(taxon.kingdom.as_deref(), Some("Animalia"));
    }

    async fn mount_json(server: &MockServer, p: &str, body: serde_json::Value) {
        Mock::given(method("GET"))
            .and(path(p))
            .respond_with(ResponseTemplate::new(200).set_body_json(body))
            .mount(server)
            .await;
    }

    #[tokio::test]
    async fn validate_an_exact_match_carries_a_col_taxon_id() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/dataset/3LXR/match/nameusage"))
            .and(query_param("scientificName", "Oniscidea"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "type": "exact",
                "usage": {
                    "id": "7NFHZ",
                    "name": "Oniscidea",
                    "rank": "suborder",
                    "status": "accepted",
                    "classification": [
                        ranked("85PX7", "Isopoda", "order"),
                        ranked("6224J", "Malacostraca", "class"),
                        ranked("RT", "Arthropoda", "phylum"),
                        ranked("N", "Animalia", "kingdom"),
                    ],
                },
            })))
            .mount(&server)
            .await;
        let client = ColClient::with_base_url(&server.uri()).without_wikidata();
        let response = client.validate("Oniscidea", None).await;
        assert!(response.valid);
        assert_eq!(response.matched_name.as_deref(), Some("Oniscidea"));
        let taxon = response.taxon.unwrap();
        assert_eq!(
            taxon.taxon_id.as_deref(),
            Some("https://www.catalogueoflife.org/data/taxon/7NFHZ")
        );
        assert_eq!(taxon.rank, "suborder");
        assert_eq!(taxon.order.as_deref(), Some("Isopoda"));
        assert_eq!(taxon.id, "Animalia/Oniscidea");
    }

    #[tokio::test]
    async fn validate_a_higher_rank_match_only_suggests_it() {
        let server = MockServer::start().await;
        mount_json(
            &server,
            "/dataset/3LXR/match/nameusage",
            json!({
                "type": "higherrank",
                "usage": {
                    "id": "4QHKL",
                    "name": "Puma",
                    "rank": "genus",
                    "status": "accepted",
                    "classification": [ranked("N", "Animalia", "kingdom")],
                },
            }),
        )
        .await;
        let client = ColClient::with_base_url(&server.uri()).without_wikidata();
        let response = client.validate("Puma fakeii", None).await;
        assert!(!response.valid);
        assert_eq!(response.suggestions.unwrap()[0].scientific_name, "Puma");
    }

    #[tokio::test]
    async fn detail_has_main_rank_ancestors_and_children_under_its_ranks() {
        let server = MockServer::start().await;
        mount_json(
            &server,
            "/dataset/3LXR/taxon/7NFHZ",
            json!({
                "id": "7NFHZ",
                "status": "accepted",
                "extinct": false,
                "name": {"scientificName": "Oniscidea", "authorship": "Latreille, 1802", "rank": "suborder"},
            }),
        )
        .await;
        mount_json(
            &server,
            "/dataset/3LXR/taxon/7NFHZ/classification",
            json!([
                ranked("N", "Animalia", "kingdom"),
                ranked("RT", "Arthropoda", "phylum"),
                ranked("SUBPH", "Crustacea", "subphylum"),
                ranked("6224J", "Malacostraca", "class"),
                ranked("85PX7", "Isopoda", "order"),
            ]),
        )
        .await;
        mount_json(
            &server,
            "/dataset/3LXR/tree/7NFHZ/children",
            json!({"result": [
                {"id": "C6ZCS", "name": "Diplocheta", "rank": "parvorder", "status": "accepted"},
                {"id": "SYN", "name": "Oldname", "rank": "parvorder", "status": "synonym"},
            ]}),
        )
        .await;
        mount_json(
            &server,
            "/dataset/3LXR/taxon/7NFHZ/vernacular",
            json!([{"name": "woodlice", "language": "eng"}]),
        )
        .await;
        let client = ColClient::with_base_url(&server.uri()).without_wikidata();
        let detail = client.get_by_id("col:7NFHZ").await.unwrap().unwrap();
        assert_eq!(detail.scientific_name, "Oniscidea");
        assert_eq!(detail.source, "col");
        assert_eq!(detail.extinct, Some(false));
        assert_eq!(
            detail.taxon_id.as_deref(),
            Some("https://www.catalogueoflife.org/data/taxon/7NFHZ")
        );
        let ancestors: Vec<_> = detail.ancestors.iter().map(|a| a.id.as_str()).collect();
        assert_eq!(
            ancestors,
            [
                "Animalia",
                "Animalia/Arthropoda",
                "Animalia/Malacostraca",
                "Animalia/Isopoda"
            ]
        );
        assert_eq!(detail.children.len(), 1);
        assert_eq!(detail.children[0].scientific_name, "Diplocheta");
        assert_eq!(detail.children[0].order.as_deref(), Some("Isopoda"));
    }

    #[tokio::test]
    async fn detail_for_a_synonym_id_is_its_accepted_taxon() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/dataset/3LXR/taxon/5ZLX"))
            .respond_with(ResponseTemplate::new(404))
            .mount(&server)
            .await;
        mount_json(
            &server,
            "/dataset/3LXR/nameusage/5ZLX",
            json!({
                "id": "5ZLX",
                "status": "synonym",
                "name": {"scientificName": "Felis concolor"},
                "accepted": {
                    "id": "4QHKG",
                    "status": "accepted",
                    "name": {"scientificName": "Puma concolor"},
                },
            }),
        )
        .await;
        mount_json(
            &server,
            "/dataset/3LXR/taxon/4QHKG",
            json!({
                "id": "4QHKG",
                "status": "accepted",
                "name": {"scientificName": "Puma concolor", "rank": "species"},
            }),
        )
        .await;
        let client = ColClient::with_base_url(&server.uri()).without_wikidata();
        let detail = client.get_by_id("col:5ZLX").await.unwrap().unwrap();
        assert_eq!(detail.scientific_name, "Puma concolor");
    }

    #[tokio::test]
    async fn exact_name_lookup_ignores_fuzzy_matches() {
        let server = MockServer::start().await;
        mount_json(
            &server,
            "/dataset/3LXR/match/nameusage",
            json!({
                "type": "fuzzy",
                "usage": {"id": "4QHKG", "name": "Puma concolor", "status": "accepted"},
            }),
        )
        .await;
        let client = ColClient::with_base_url(&server.uri()).without_wikidata();
        assert!(client
            .get_by_exact_name("Puma concolar", None)
            .await
            .unwrap()
            .is_none());
    }

    #[tokio::test]
    async fn detail_of_an_unknown_id_is_none() {
        let server = MockServer::start().await;
        let client = ColClient::with_base_url(&server.uri()).without_wikidata();
        assert!(client.get_by_id("col:NOPE").await.unwrap().is_none());
        assert!(client.get_by_id("col:not an id").await.unwrap().is_none());
    }

    /// Live ChecklistBank and Wikidata; run with `--ignored`.
    #[tokio::test]
    #[ignore]
    async fn live_lookups() {
        let client = ColClient::new();
        for q in [
            "cougar",
            "woodlice",
            "Oniscidea",
            "Felis concolor",
            "quercus agrifolia",
        ] {
            let results = client.search(q, 5).await;
            println!("search {q:?}:");
            for r in &results {
                println!(
                    "  {} | {:?} | {} | {:?} | syn {:?} | photo {}",
                    r.scientific_name,
                    r.common_name,
                    r.rank,
                    r.taxon_id,
                    r.matched_synonym,
                    r.photo_url.is_some()
                );
            }
            assert!(!results.is_empty(), "{q}");
        }
        let d = client.get_by_id("col:7NFHZ").await.unwrap().unwrap();
        println!(
            "detail: {} {:?} {:?} ancestors {:?} children {:?} wikidata {:?} photo {}",
            d.scientific_name,
            d.common_name,
            d.rank,
            d.ancestors.iter().map(|a| &a.id).collect::<Vec<_>>(),
            d.children
                .iter()
                .map(|c| &c.scientific_name)
                .collect::<Vec<_>>(),
            d.wikidata_url,
            d.photo_url.is_some()
        );
        assert_eq!(d.scientific_name, "Oniscidea");
        let v = client.validate("Puma concolor", Some("Animalia")).await;
        println!("validate: {} {:?}", v.valid, v.taxon.map(|t| t.taxon_id));
        assert!(v.valid);
        let kids = client
            .get_children_by_name("Puma", Some("Animalia"), 0, 20)
            .await
            .unwrap()
            .children;
        println!(
            "children of Puma: {:?}",
            kids.iter().map(|k| &k.scientific_name).collect::<Vec<_>>()
        );
        let by_name = client.get_by_name("Felis concolor", None).await.unwrap();
        println!(
            "by name Felis concolor: {:?}",
            by_name.map(|d| d.scientific_name)
        );
    }
}
