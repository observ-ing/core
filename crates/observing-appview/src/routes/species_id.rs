use axum::{
    extract::{Query, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    Json,
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use tracing::{debug, error};
use utoipa::{IntoParams, ToSchema};

use crate::auth::AuthUser;
use crate::error::ErrorResponse;
use crate::species_id_client::{
    CropBox, IdentifyResponse, RankFallback, SpeciesIdClient, SpeciesIdStatus, TaxonRank,
};
use crate::state::AppState;
use crate::taxonomy_client::{TaxonResult, TaxonomyClient};

#[derive(Debug, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct IdentifyRequest {
    /// Base64-encoded image data
    image: String,
    /// Where the photo was taken. With `longitude`, lets the model flag
    /// suggestions that are out of range.
    #[serde(default)]
    latitude: Option<f64>,
    #[serde(default)]
    longitude: Option<f64>,
    /// Maximum number of suggestions to return.
    #[serde(default)]
    limit: Option<usize>,
    /// Region of the image to identify, e.g. the organism the user boxed.
    /// When absent the whole image is used.
    #[serde(default)]
    crop: Option<IdentifyCrop>,
    /// Route to the faster live-loop model (ViT-L). The continuous camera
    /// preview sets this; the upload/capture re-ID leaves it false so it gets
    /// the full-accuracy model. Falls back to the full model when no live
    /// service is configured.
    #[serde(default)]
    live: bool,
}

/// A rectangle within the image, in fractions of its width and height
/// (0.0–1.0) with the origin at the top-left, measured on the image as
/// displayed (after EXIF orientation).
#[derive(Debug, Clone, Copy, Deserialize, ToSchema)]
#[schema(as = SpeciesIdCrop)]
pub struct IdentifyCrop {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

impl From<IdentifyCrop> for CropBox {
    fn from(c: IdentifyCrop) -> Self {
        CropBox {
            x: c.x,
            y: c.y,
            width: c.width,
            height: c.height,
        }
    }
}

/// A single ranked AI suggestion enriched with the GBIF match (when the
/// scientific name resolves to a known taxon). The frontend treats a
/// suggestion with `taxonMatch` set the same as a user picking from the
/// autocomplete: the kingdom/rank fields disappear and the match indicator
/// shows "Existing taxon".
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
#[schema(as = SpeciesSuggestion)]
pub struct EnrichedSpeciesSuggestion {
    pub scientific_name: String,
    pub confidence: f32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub common_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kingdom: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub phylum: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub class: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub order: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub family: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub genus: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub in_range: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub taxon_match: Option<TaxonResult>,
}

/// The most specific taxon above species the model is confident about, for
/// photos where it can't tell close relatives apart (e.g. "Bumble bees,
/// *Bombus*"), enriched with the GBIF match like a suggestion.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
#[schema(as = RankFallback)]
pub struct EnrichedRankFallback {
    #[schema(value_type = String, example = "genus")]
    pub rank: TaxonRank,
    pub scientific_name: String,
    /// Share of the model's probability that falls on species in this taxon,
    /// from 0 to 1. Not on the same scale as a suggestion's `confidence`.
    pub confidence: f32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub common_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kingdom: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub phylum: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub class: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub order: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub family: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub taxon_match: Option<TaxonResult>,
}

#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
#[schema(as = IdentifyResponse)]
pub struct EnrichedIdentifyResponse {
    pub suggestions: Vec<EnrichedSpeciesSuggestion>,
    /// A broader answer for when no species is confident but its genus (or
    /// family, and so on) is. Absent when the top species is confident on its
    /// own, or when no rank is.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fallback: Option<EnrichedRankFallback>,
    pub model_version: String,
    pub inference_time_ms: u64,
}

/// Identify the species in a photo.
///
/// Returns ranked suggestions from the species identification model, each
/// matched against GBIF where the name resolves. Requires authentication to
/// prevent abuse.
#[utoipa::path(
    post,
    path = "/api/species-id",
    operation_id = "identify_species",
    tag = "species-id",
    request_body = IdentifyRequest,
    security(("session" = []), ("bearer" = [])),
    responses(
        (status = 200, description = "Ranked suggestions", body = EnrichedIdentifyResponse),
        (status = 400, description = "The crop box is invalid", body = ErrorResponse),
        (status = 401, description = "Not signed in", body = ErrorResponse),
        (status = 502, description = "The identification service failed", body = ErrorResponse),
        (status = 503, description = "No identification service is configured", body = ErrorResponse),
    )
)]
pub async fn identify(
    State(state): State<AppState>,
    _user: AuthUser,
    Json(body): Json<IdentifyRequest>,
) -> impl IntoResponse {
    let crop = body.crop.map(CropBox::from);
    if let Some(response) = invalid_crop_response(crop.as_ref()) {
        return response;
    }
    let Some(client) = select_client(&state, body.live) else {
        return not_configured();
    };

    match client
        .identify(&body.image, crop, body.latitude, body.longitude, body.limit)
        .await
    {
        Ok(response) => Json(enrich_suggestions(&state, response).await).into_response(),
        Err(e) => {
            error!(error = %e, "Species identification failed");
            (
                StatusCode::BAD_GATEWAY,
                Json(ErrorResponse {
                    error: "Species identification failed".into(),
                }),
            )
                .into_response()
        }
    }
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct StatusQuery {
    /// Check the live-loop (ViT-L) service instead of the full model.
    #[serde(default)]
    live: bool,
}

/// Check whether species identification is warm.
///
/// Reports whether the species-id service has a warm instance and, if not,
/// roughly how long until an identify request would come back. The check
/// itself wakes a cold service, so the frontend calls this as soon as the
/// user starts a flow that will need an ID (e.g. opening the upload modal)
/// to get the boot underway while they pick a photo. Authenticated like
/// `identify` so anonymous traffic can't keep the service awake.
#[utoipa::path(
    get,
    path = "/api/species-id/status",
    operation_id = "get_species_id_status",
    tag = "species-id",
    params(StatusQuery),
    security(("session" = []), ("bearer" = [])),
    responses(
        (status = 200, description = "Whether the service is warm, and if not, roughly how long it will take", body = SpeciesIdStatus),
        (status = 401, description = "Not signed in", body = ErrorResponse),
        (status = 503, description = "No identification service is configured", body = ErrorResponse),
    )
)]
pub async fn status(
    State(state): State<AppState>,
    _user: AuthUser,
    Query(query): Query<StatusQuery>,
) -> impl IntoResponse {
    match select_client(&state, query.live) {
        Some(client) => Json(client.status().await).into_response(),
        None => not_configured(),
    }
}

/// Live requests prefer the faster ViT-L service, falling back to the full
/// model when no live service is configured (e.g. local dev). Non-live
/// requests (upload/capture re-ID) always use the full-accuracy model.
fn select_client(state: &AppState, live: bool) -> Option<&Arc<SpeciesIdClient>> {
    match (live, &state.species_id_live, &state.species_id) {
        (true, Some(live), _) => Some(live),
        (_, _, full) => full.as_ref(),
    }
}

fn not_configured() -> Response {
    (
        StatusCode::SERVICE_UNAVAILABLE,
        Json(ErrorResponse {
            error: "Species identification service not configured".into(),
        }),
    )
        .into_response()
}

/// Hydrate AI suggestions, and the rank fallback, with GBIF match data,
/// photo, and common name. See [`match_name`]. All of it is best-effort.
async fn enrich_suggestions(
    state: &AppState,
    response: IdentifyResponse,
) -> EnrichedIdentifyResponse {
    let suggestion_matches = futures::future::join_all(
        response
            .suggestions
            .iter()
            .map(|s| match_name(&state.taxonomy, &s.scientific_name, s.kingdom.as_deref())),
    );
    let fallback_match = async {
        match &response.fallback {
            Some(f) => {
                Some(match_name(&state.taxonomy, &f.scientific_name, f.kingdom.as_deref()).await)
            }
            None => None,
        }
    };
    let (results, fallback_match) = tokio::join!(suggestion_matches, fallback_match);

    let suggestions = response
        .suggestions
        .into_iter()
        .zip(results)
        .map(
            |(
                s,
                NameMatch {
                    taxon_match,
                    common_name,
                },
            )| {
                if let Some(ref m) = taxon_match {
                    debug!(
                        scientific_name = %s.scientific_name,
                        matched_id = %m.id,
                        matched_rank = %m.rank,
                        "Hydrated AI suggestion with GBIF match"
                    );
                }
                EnrichedSpeciesSuggestion {
                    scientific_name: s.scientific_name,
                    confidence: s.confidence,
                    common_name: s.common_name.or(common_name),
                    kingdom: s.kingdom,
                    phylum: s.phylum,
                    class: s.class,
                    order: s.order,
                    family: s.family,
                    genus: s.genus,
                    in_range: s.in_range,
                    taxon_match,
                }
            },
        )
        .collect();

    let fallback = response
        .fallback
        .zip(fallback_match)
        .map(|(f, name_match)| enrich_fallback(f, name_match));

    EnrichedIdentifyResponse {
        suggestions,
        fallback,
        model_version: response.model_version,
        inference_time_ms: response.inference_time_ms,
    }
}

fn enrich_fallback(fallback: RankFallback, name_match: NameMatch) -> EnrichedRankFallback {
    let RankFallback {
        rank,
        scientific_name,
        confidence,
        kingdom,
        phylum,
        class,
        order,
        family,
    } = fallback;
    EnrichedRankFallback {
        rank,
        scientific_name,
        confidence,
        common_name: name_match.common_name,
        kingdom,
        phylum,
        class,
        order,
        family,
        taxon_match: name_match.taxon_match,
    }
}

/// What GBIF knows about a name the model returned.
struct NameMatch {
    /// Set when `validate` resolves the name to a known taxon.
    taxon_match: Option<TaxonResult>,
    /// GBIF's vernacular name, for when the model's labels have none.
    common_name: Option<String>,
}

/// Look up a species, genus or family name the model returned.
///
/// We run `validate` (decides whether the name resolves to a known taxon)
/// and `get_by_name` in parallel. The validate result's `taxon` field comes
/// from the GBIF species-search shape, which has sparse photoUrl/vernacular
/// fields — so when validate matches, we pull `photoUrl` and `commonName`
/// off the `get_by_name` `TaxonDetail` (which resolves to the canonical usage
/// key, sources the photo from Wikidata Commons P18, and merges in GBIF's
/// vernacular-names endpoint).
///
/// Failures are silently ignored — all three fields are best-effort.
async fn match_name(taxonomy: &TaxonomyClient, name: &str, kingdom: Option<&str>) -> NameMatch {
    let (validate_result, by_name_detail) = tokio::join!(taxonomy.validate(name, kingdom), async {
        taxonomy.get_by_name(name, kingdom).await.ok().flatten()
    });

    let taxon_match = validate_result
        .filter(|v| v.valid)
        .and_then(|v| v.taxon)
        .map(|mut t| {
            if let Some(ref detail) = by_name_detail {
                if t.photo_url.is_none() {
                    t.photo_url = detail.photo_url.clone();
                }
                if t.common_name.is_none() {
                    t.common_name = detail.common_name.clone();
                }
            }
            t
        });
    NameMatch {
        taxon_match,
        common_name: by_name_detail.and_then(|t| t.common_name),
    }
}

/// A 400 response when `crop` is present but invalid. Checked before a
/// client is chosen, so a bad crop is reported even with no service
/// configured, and never reaches species-id to come back as a 502.
fn invalid_crop_response(crop: Option<&CropBox>) -> Option<axum::response::Response> {
    let message = crop?.validate().err()?;
    Some(
        (
            StatusCode::BAD_REQUEST,
            Json(ErrorResponse {
                error: format!("Invalid crop: {message}"),
            }),
        )
            .into_response(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn crop(x: f64, y: f64, width: f64, height: f64) -> CropBox {
        CropBox {
            x,
            y,
            width,
            height,
        }
    }

    #[tokio::test]
    async fn invalid_crop_is_a_400_with_a_json_error() {
        let response = invalid_crop_response(Some(&crop(0.0, 0.0, 0.0, 0.5))).unwrap();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
        let error = json["error"].as_str().unwrap();
        assert!(error.starts_with("Invalid crop: "), "{error}");
    }

    #[test]
    fn valid_or_missing_crop_passes() {
        assert!(invalid_crop_response(None).is_none());
        assert!(invalid_crop_response(Some(&crop(0.0, 0.0, 1.0, 1.0))).is_none());
    }

    #[test]
    fn enriched_fallback_keeps_the_model_fields_and_adds_the_gbif_ones() {
        let fallback = RankFallback {
            rank: TaxonRank::Genus,
            scientific_name: "Bombus".into(),
            confidence: 0.75,
            kingdom: Some("Animalia".into()),
            phylum: None,
            class: None,
            order: None,
            family: Some("Apidae".into()),
        };
        let enriched = enrich_fallback(
            fallback,
            NameMatch {
                taxon_match: None,
                common_name: Some("Bumble bees".into()),
            },
        );
        assert_eq!(
            serde_json::to_value(&enriched).unwrap(),
            serde_json::json!({
                "rank": "genus",
                "scientificName": "Bombus",
                "confidence": 0.75,
                "commonName": "Bumble bees",
                "kingdom": "Animalia",
                "family": "Apidae",
            })
        );
    }

    #[test]
    fn response_without_fallback_omits_it() {
        let response = EnrichedIdentifyResponse {
            suggestions: vec![],
            fallback: None,
            model_version: "v".into(),
            inference_time_ms: 1,
        };
        let json = serde_json::to_value(&response).unwrap();
        assert!(json.get("fallback").is_none(), "{json}");
    }
}
