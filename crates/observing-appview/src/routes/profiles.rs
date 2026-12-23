use atproto_identity::Did;
use axum::extract::{Path, Query, State};
use axum::Json;
use observing_db::types::{ProfileFeedOptions, ProfileFeedType};
use serde::Deserialize;
use utoipa::IntoParams;

use crate::auth::session_did;
use crate::constants;
use crate::enrichment::{self, ProfileSummary};
use crate::error::{AppError, ErrorResponse};
use crate::responses::{ProfileCounts, ProfileFeedResponse};
use crate::state::AppState;

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct ProfileFeedParams {
    /// Page size. Values above 100 are clamped.
    #[param(default = json!(constants::DEFAULT_FEED_LIMIT))]
    limit: Option<i64>,
    /// `cursor` from the previous page.
    cursor: Option<String>,
    /// `observations` or `identifications` to return only that kind of
    /// activity; anything else returns both.
    #[serde(rename = "type")]
    feed_type: Option<String>,
}

/// Get a user's profile and activity.
///
/// Returns the profile, activity counts, and a page of the user's
/// occurrences and identifications.
#[utoipa::path(
    get,
    path = "/api/profiles/{did}/feed",
    tag = "profiles",
    params(("did" = String, Path, description = "The user's DID"), ProfileFeedParams),
    security((), ("session" = []), ("bearer" = [])),
    responses(
        (status = 200, description = "The profile and a page of activity", body = ProfileFeedResponse),
        (status = 400, description = "Invalid DID", body = ErrorResponse),
    )
)]
pub async fn get_profile_feed(
    State(state): State<AppState>,
    headers: axum::http::HeaderMap,
    Path(did): Path<String>,
    Query(params): Query<ProfileFeedParams>,
) -> Result<Json<ProfileFeedResponse>, AppError> {
    // Validate the path DID up front: a malformed identifier is rejected with
    // 400 instead of fanning out into a DB feed query and an outbound
    // app.bsky.actor.getProfile call. Mirrors the media blob handler.
    let did =
        Did::new_owned(&did).map_err(|e| AppError::BadRequest(format!("Invalid DID: {e}")))?;

    let limit = params
        .limit
        .unwrap_or(constants::DEFAULT_FEED_LIMIT)
        .min(constants::MAX_FEED_LIMIT);

    let feed_type = match params.feed_type.as_deref() {
        Some("observations") => ProfileFeedType::Observations,
        Some("identifications") => ProfileFeedType::Identifications,
        _ => ProfileFeedType::All,
    };

    let options = ProfileFeedOptions {
        limit: Some(limit),
        cursor: params.cursor,
        feed_type: Some(feed_type),
    };

    // The profile lookup is an outbound HTTP call that doesn't need the feed,
    // so overlap it with the DB queries rather than waiting for them.
    let (result, profile) = tokio::join!(
        observing_db::feeds::get_profile_feed(&state.pool, did.as_str(), &options),
        state.resolver.get_profile(did.as_str()),
    );
    let result = result?;

    let viewer = session_did(&state.pool, &headers).await;
    let (occurrences, identifications) = tokio::join!(
        enrichment::enrich_occurrences(
            &state.pool,
            &state.resolver,
            &state.taxonomy,
            &result.occurrences,
            viewer.as_deref(),
        ),
        enrichment::enrich_identifications(&state.pool, &state.resolver, &result.identifications),
    );

    let next_cursor = occurrences
        .last()
        .map(|o| o.created_at.clone())
        .or_else(|| {
            result
                .identifications
                .last()
                .map(|i| i.date_identified.to_string())
        });

    Ok(Json(ProfileFeedResponse {
        profile: ProfileSummary {
            did: did.as_str().to_string(),
            handle: profile.as_ref().map(|p| p.handle.clone()),
            display_name: profile.as_ref().and_then(|p| p.display_name.clone()),
            avatar: profile.as_ref().and_then(|p| p.avatar.clone()),
        },
        counts: ProfileCounts {
            observations: result.counts.observations,
            identifications: result.counts.identifications,
            species: result.counts.species,
        },
        occurrences,
        identifications,
        cursor: next_cursor,
    }))
}
