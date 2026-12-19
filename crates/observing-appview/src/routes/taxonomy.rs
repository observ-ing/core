use axum::extract::{Path, Query, State};
use axum::Json;
use observing_db::types::TaxonOccurrenceOptions;
use serde::Deserialize;
use utoipa::IntoParams;

use crate::auth::session_did;
use crate::constants;
use crate::enrichment;
use crate::error::{AppError, ErrorResponse};
use crate::responses::{OccurrenceListResponse, TaxonSearchResponse};
use crate::state::AppState;
use crate::taxonomy_client::{
    TaxonDetail, TaxonDetailWithCount, TaxonResult, TaxonomyClientError, ValidateResponse,
};

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct SearchParams {
    /// Search text, at least 2 characters.
    #[param(required = true, value_type = String)]
    q: Option<String>,
}

/// Search taxa by name.
///
/// Full-text search of the GBIF backbone taxonomy, for autocomplete. Returns
/// up to 10 matches.
#[utoipa::path(
    get,
    path = "/api/taxa/search",
    operation_id = "search_taxa",
    tag = "taxonomy",
    params(SearchParams),
    responses(
        (status = 200, description = "Matching taxa", body = TaxonSearchResponse),
        (status = 400, description = "`q` missing or too short", body = ErrorResponse),
    )
)]
pub async fn search(
    State(state): State<AppState>,
    Query(params): Query<SearchParams>,
) -> Result<Json<TaxonSearchResponse>, AppError> {
    let query = params
        .q
        .ok_or_else(|| AppError::BadRequest("q is required".into()))?;

    if query.len() < constants::MIN_SEARCH_QUERY_LENGTH {
        return Err(AppError::BadRequest(format!(
            "Search query must be at least {} characters",
            constants::MIN_SEARCH_QUERY_LENGTH
        )));
    }

    let results = state
        .taxonomy
        .search(&query, None)
        .await
        .unwrap_or_default();

    Ok(Json(TaxonSearchResponse { results }))
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct ValidateParams {
    /// Scientific name to check.
    #[param(required = true, value_type = String)]
    name: Option<String>,
    /// Kingdom hint, to disambiguate names used in more than one kingdom.
    kingdom: Option<String>,
}

/// Check a scientific name against GBIF.
#[utoipa::path(
    get,
    path = "/api/taxa/validate",
    operation_id = "validate_taxon",
    tag = "taxonomy",
    params(ValidateParams),
    responses(
        (status = 200, description = "Whether the name matched, with the match or close suggestions", body = ValidateResponse),
        (status = 400, description = "`name` missing", body = ErrorResponse),
    )
)]
pub async fn validate(
    State(state): State<AppState>,
    Query(params): Query<ValidateParams>,
) -> Result<Json<ValidateResponse>, AppError> {
    let name = params
        .name
        .ok_or_else(|| AppError::BadRequest("name is required".into()))?;

    match state
        .taxonomy
        .validate(&name, params.kingdom.as_deref())
        .await
    {
        Some(result) => Ok(Json(result)),
        None => Ok(Json(ValidateResponse {
            valid: false,
            matched_name: None,
            taxon: None,
            suggestions: Some(vec![]),
        })),
    }
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct TaxonOccurrenceParams {
    /// Page size. Values above 100 are clamped.
    #[param(default = json!(constants::DEFAULT_FEED_LIMIT))]
    limit: Option<i64>,
    /// `cursor` from the previous page.
    cursor: Option<String>,
}

/// Get a taxon by kingdom and name.
#[utoipa::path(
    get,
    path = "/api/taxa/{kingdom}/{name}",
    tag = "taxonomy",
    params(("kingdom" = String, Path, description = "Kingdom name, e.g. `Plantae`"), ("name" = String, Path, description = "Scientific name, with spaces written as dashes (e.g. `Morus-alba`)")),
    responses(
        (status = 200, description = "The taxon, with how many occurrences it has", body = TaxonDetailWithCount),
        (status = 404, description = "No such taxon", body = ErrorResponse),
    )
)]
pub async fn get_taxon_by_kingdom_name(
    State(state): State<AppState>,
    Path((kingdom, name)): Path<(String, String)>,
) -> Result<Json<TaxonDetailWithCount>, AppError> {
    // Frontend uses dashes in URLs (e.g., "Morus-alba"), convert to spaces
    let name = name.replace('-', " ");

    let detail = state
        .taxonomy
        .get_by_name(&name, Some(&kingdom))
        .await?
        .ok_or_else(|| AppError::NotFound("Taxon not found".into()))?;

    let count = observing_db::feeds::count_occurrences_by_taxon(
        &state.pool,
        &name,
        &detail.rank,
        Some(&kingdom),
    )
    .await
    .unwrap_or(0);

    Ok(Json(TaxonDetailWithCount {
        detail,
        observation_count: count,
    }))
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct ChildrenParams {
    /// How many children to skip, in the taxonomy's order.
    #[param(default = 0)]
    offset: Option<u32>,
    /// Page size. Values above 100 are clamped.
    #[param(default = json!(DEFAULT_CHILDREN_LIMIT))]
    limit: Option<u32>,
}

const DEFAULT_CHILDREN_LIMIT: u32 = 20;
const MAX_CHILDREN_LIMIT: u32 = 100;

/// Response header saying whether the taxon has children past this page.
pub const HAS_MORE_HEADER: &str = "x-has-more";

/// List a taxon's child taxa.
///
/// One page of children in the taxonomy's order. The `X-Has-More` header
/// says whether there are more to fetch at `offset + limit`; a page can
/// hold fewer than `limit` children (unaccepted and duplicate names are
/// dropped) even when there are.
#[utoipa::path(
    get,
    path = "/api/taxa/{kingdom}/{name}/children",
    tag = "taxonomy",
    params(("kingdom" = String, Path, description = "Kingdom name, e.g. `Plantae`"), ("name" = String, Path, description = "Scientific name, with spaces written as dashes (e.g. `Morus-alba`)"), ChildrenParams),
    responses(
        (status = 200, description = "A page of children; empty if none were found", body = Vec<TaxonResult>,
            headers(("X-Has-More" = bool, description = "Whether there are children past this page"))),
    )
)]
pub async fn get_children_by_kingdom_name(
    State(state): State<AppState>,
    Path((kingdom, name)): Path<(String, String)>,
    Query(params): Query<ChildrenParams>,
) -> Result<([(&'static str, &'static str); 1], Json<Vec<TaxonResult>>), AppError> {
    let name = name.replace('-', " ");
    let offset = params.offset.unwrap_or(0);
    let limit = params
        .limit
        .unwrap_or(DEFAULT_CHILDREN_LIMIT)
        .clamp(1, MAX_CHILDREN_LIMIT);
    let page = state
        .taxonomy
        .get_children(&name, Some(&kingdom), offset, limit)
        .await
        .unwrap_or_default();
    let has_more = if page.has_more { "true" } else { "false" };
    Ok(([(HAS_MORE_HEADER, has_more)], Json(page.children)))
}

/// List occurrences of a taxon, by kingdom and name.
///
/// Matches on the community identification, so includes occurrences of
/// descendant taxa.
#[utoipa::path(
    get,
    path = "/api/taxa/{kingdom}/{name}/occurrences",
    tag = "taxonomy",
    params(("kingdom" = String, Path, description = "Kingdom name, e.g. `Plantae`"), ("name" = String, Path, description = "Scientific name, with spaces written as dashes (e.g. `Morus-alba`)"), TaxonOccurrenceParams),
    security((), ("session" = []), ("bearer" = [])),
    responses(
        (status = 200, description = "A page of occurrences", body = OccurrenceListResponse),
    )
)]
pub async fn get_taxon_occurrences_by_kingdom_name(
    State(state): State<AppState>,
    headers: axum::http::HeaderMap,
    Path((kingdom, name)): Path<(String, String)>,
    Query(params): Query<TaxonOccurrenceParams>,
) -> Result<Json<OccurrenceListResponse>, AppError> {
    let limit = params
        .limit
        .unwrap_or(constants::DEFAULT_FEED_LIMIT)
        .min(constants::MAX_FEED_LIMIT);
    let name = name.replace('-', " ");

    // Look up taxon to get rank
    let detail = state
        .taxonomy
        .get_by_name(&name, Some(&kingdom))
        .await
        .unwrap_or(None);
    let rank = detail
        .as_ref()
        .map(|d| d.rank.clone())
        .unwrap_or_else(|| "species".to_string());

    let options = TaxonOccurrenceOptions {
        limit: Some(limit),
        cursor: params.cursor,
        kingdom: Some(kingdom),
    };

    let rows = observing_db::feeds::get_occurrences_by_taxon(
        &state.pool,
        &name,
        &rank,
        &options,
        &state.hidden_dids,
    )
    .await?;

    let viewer = session_did(&state.pool, &headers).await;
    let occurrences = enrichment::enrich_occurrences(
        &state.pool,
        &state.resolver,
        &state.taxonomy,
        &rows,
        viewer.as_deref(),
    )
    .await;

    let next_cursor = occurrences.last().map(|o| o.feed_cursor());

    Ok(Json(OccurrenceListResponse {
        occurrences,
        cursor: next_cursor,
    }))
}

/// Resolve `/api/taxa/{id}`-style input to a TaxonDetail. Accepts a GBIF id
/// (`gbif:NNN` / bare numeric), a Catalogue of Life id (`col:ID`), or a
/// scientific name (e.g. a kingdom
/// name like `Animalia`).
async fn resolve_taxon_by_id_or_name(
    state: &AppState,
    id: &str,
) -> Result<Option<TaxonDetail>, TaxonomyClientError> {
    if let Some(detail) = state.taxonomy.get_by_id(id).await? {
        return Ok(Some(detail));
    }
    if id.starts_with("gbif:") || id.starts_with("col:") || id.parse::<u64>().is_ok() {
        return Ok(None);
    }
    state.taxonomy.get_by_name(id, None).await
}

/// Get a taxon by id.
#[utoipa::path(
    get,
    path = "/api/taxa/{id}",
    tag = "taxonomy",
    params(("id" = String, Path, description = "GBIF taxon id (`gbif:2878688` or `2878688`), Catalogue of Life id (`col:4QHKG`), or a scientific name")),
    responses(
        (status = 200, description = "The taxon, with how many occurrences it has", body = TaxonDetailWithCount),
        (status = 404, description = "No such taxon", body = ErrorResponse),
    )
)]
pub async fn get_taxon_by_id(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<TaxonDetailWithCount>, AppError> {
    let detail = resolve_taxon_by_id_or_name(&state, &id)
        .await?
        .ok_or_else(|| AppError::NotFound("Taxon not found".into()))?;

    let count = observing_db::feeds::count_occurrences_by_taxon(
        &state.pool,
        &detail.scientific_name,
        &detail.rank,
        detail.kingdom.as_deref(),
    )
    .await
    .unwrap_or(0);

    Ok(Json(TaxonDetailWithCount {
        detail,
        observation_count: count,
    }))
}

/// List occurrences of a taxon, by id.
///
/// Matches on the community identification, so includes occurrences of
/// descendant taxa.
#[utoipa::path(
    get,
    path = "/api/taxa/{id}/occurrences",
    tag = "taxonomy",
    params(("id" = String, Path, description = "GBIF taxon id (`gbif:2878688` or `2878688`), Catalogue of Life id (`col:4QHKG`), or a scientific name"), TaxonOccurrenceParams),
    security((), ("session" = []), ("bearer" = [])),
    responses(
        (status = 200, description = "A page of occurrences", body = OccurrenceListResponse),
    )
)]
pub async fn get_taxon_occurrences_by_id(
    State(state): State<AppState>,
    headers: axum::http::HeaderMap,
    Path(id): Path<String>,
    Query(params): Query<TaxonOccurrenceParams>,
) -> Result<Json<OccurrenceListResponse>, AppError> {
    let limit = params
        .limit
        .unwrap_or(constants::DEFAULT_FEED_LIMIT)
        .min(constants::MAX_FEED_LIMIT);

    // Look up taxon to get name + rank
    let detail = resolve_taxon_by_id_or_name(&state, &id)
        .await
        .unwrap_or(None);

    let (name, rank, kingdom) = match detail {
        Some(ref d) => (d.scientific_name.clone(), d.rank.clone(), d.kingdom.clone()),
        None => (id.clone(), "species".to_string(), None),
    };

    let options = TaxonOccurrenceOptions {
        limit: Some(limit),
        cursor: params.cursor,
        kingdom,
    };

    let rows = observing_db::feeds::get_occurrences_by_taxon(
        &state.pool,
        &name,
        &rank,
        &options,
        &state.hidden_dids,
    )
    .await?;

    let viewer = session_did(&state.pool, &headers).await;
    let occurrences = enrichment::enrich_occurrences(
        &state.pool,
        &state.resolver,
        &state.taxonomy,
        &rows,
        viewer.as_deref(),
    )
    .await;

    let next_cursor = occurrences.last().map(|o| o.feed_cursor());

    Ok(Json(OccurrenceListResponse {
        occurrences,
        cursor: next_cursor,
    }))
}
