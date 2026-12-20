use atrium_api::types::{BlobRef as AtriumBlobRef, TypedBlobRef};
use axum::extract::{Path, State};
use axum::Json;
use jacquard_common::deps::smol_str::SmolStr;
use jacquard_common::types::collection::Collection;
use jacquard_common::types::string::Datetime;
use jacquard_common::types::tid::Tid;
use jacquard_common::types::uri::UriValue;
use observing_db::types::{
    BlobEntry, BlobImage, BlobRef as DbBlobRef, CrosspostLink, ExternalRecordEntry,
};
use observing_lexicons::bio_lexicons::temp::v0_1::media::MediaRecord;
use observing_lexicons::bio_lexicons::temp::v0_1::occurrence::{
    ExternalRecord, ExternalRecordService, Occurrence, OccurrenceOrganismQuantityType,
    OccurrenceRecord,
};
use observing_lexicons::com_atproto::repo::strong_ref::StrongRef;
use serde::Deserialize;
use serde_json::json;
use tracing::{info, warn};
use ts_rs::TS;
use utoipa::ToSchema;

use crate::auth::{self, AuthUser};
use crate::constants;
use crate::error::{AppError, ErrorResponse};
use crate::inat::guard::{self, CrosspostRequest, Refusal};
use crate::responses::{RecordCreatedResponse, SuccessResponse};
use crate::state::{AgentType, AppState};
use crate::validation::validate_license;
use jacquard_common::types::string::AtUri;
use std::str::FromStr;

use super::auto_id;

mod upsert;
use super::remarks::{self, PreparedRemark, RemarkTerm};

#[derive(Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "bindings/")]
pub struct CreateOccurrenceRequest {
    latitude: f64,
    longitude: f64,
    #[ts(optional)]
    coordinate_uncertainty_in_meters: Option<i32>,
    /// Darwin Core dwc:organismQuantity — free text (a count, a range like
    /// "10-100", or a categorical value like "many"). Written verbatim.
    #[ts(optional)]
    organism_quantity: Option<String>,
    /// Darwin Core dwc:organismQuantityType — the quantification system the
    /// quantity uses ("individuals", "percent-cover", or an open-vocab value).
    #[ts(optional)]
    organism_quantity_type: Option<String>,
    #[ts(optional)]
    event_date: Option<String>,
    /// References to this same occurrence held on another service. Capped at
    /// `constants::MAX_EXTERNAL_RECORDS` by the lexicon.
    #[ts(optional)]
    external_records: Option<Vec<ExternalRecordInput>>,
    #[ts(optional)]
    images: Option<Vec<ImageUpload>>,
    /// License URI applied to each uploaded media record (e.g.
    /// `https://creativecommons.org/licenses/by/4.0/`). Validated against
    /// `validation::ALLOWED_LICENSES`; a retired SPDX identifier is upgraded to
    /// its URI rather than rejected. When omitted, the PDS media record stores
    /// no license.
    #[ts(optional)]
    license: Option<String>,
    #[ts(optional)]
    scientific_name: Option<String>,
    #[ts(optional)]
    taxon_rank: Option<String>,
    /// Optional kingdom hint from a GBIF autocomplete pick. Disambiguates
    /// genus-level names for the auto-identification's GBIF validate call
    /// and acts as a fallback when validation doesn't return a kingdom.
    #[ts(optional)]
    kingdom: Option<String>,
    /// Stable taxon URI from a GBIF autocomplete pick (e.g. a GBIF species
    /// URI). Written to the auto-created identification's `taxonID` field.
    #[ts(optional)]
    taxon_id: Option<String>,
    /// Darwin Core dwc:occurrenceRemarks — the observer's own notes on the
    /// organism. Written as a separate `bio.lexicons.temp.v0-1.remark` record
    /// that the occurrence references; blank or omitted writes none.
    #[ts(optional)]
    occurrence_remarks: Option<String>,
    /// Darwin Core dwc:eventRemarks — notes on the time and place. Written the
    /// same way as the occurrence remarks.
    #[ts(optional)]
    event_remarks: Option<String>,
    /// Also post the occurrence to the user's linked iNaturalist account.
    /// Clients decide this from the user's preferences; the server doesn't
    /// fall back to them. Ignored without a linked account, or when
    /// `externalRecords` already names an iNaturalist observation.
    #[ts(optional)]
    crosspost_to_inaturalist: Option<bool>,
    /// AT URI of one of the caller's own occurrences that this one duplicates:
    /// another organism in the same photos, seen at the same time and place.
    /// The new record points at the source's existing media records rather
    /// than uploading copies of them. Which of those photos it keeps, and
    /// where `images` go among them, is `photoOrder`; without one, it keeps
    /// all of them, followed by `images`.
    #[ts(optional)]
    duplicate_of: Option<String>,
    /// The new occurrence's photos, in order: each entry is one of the
    /// `duplicateOf` occurrence's photos, by blob CID, or one of `images`, by
    /// index. Every entry of `images` must appear in it exactly once.
    #[ts(optional)]
    photo_order: Option<Vec<PhotoOrderEntry>>,
    /// Record key for the new occurrence, a TID the client chose once for
    /// this draft and sends on every attempt to create it. When the caller's
    /// repo already holds an occurrence at this key (an earlier attempt got
    /// through, though its response never arrived), the request is applied to
    /// that occurrence instead of creating another. Omitted, the server
    /// chooses a key.
    #[ts(optional)]
    rkey: Option<String>,
}

impl RemarkTexts for CreateOccurrenceRequest {
    fn remark_text(&self, term: RemarkTerm) -> Option<&str> {
        match term {
            RemarkTerm::Occurrence => self.occurrence_remarks.as_deref(),
            RemarkTerm::Event => self.event_remarks.as_deref(),
        }
    }
}

/// One `externalRecords` entry from the submit/edit form: this same occurrence
/// as held by another service. Both create and update send the full list, so an
/// edit round-trips whatever the form was populated with.
#[derive(Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "bindings/")]
pub struct ExternalRecordInput {
    /// Permalink of the record on the holding service, or an `at://` URI for a
    /// record in another AT Protocol lexicon.
    uri: String,
    /// Short service identifier (`inaturalist`, `bugguide`, an app name).
    /// Optional — the client derives it from the URI host where it recognizes
    /// one, and omits it otherwise rather than guessing.
    #[ts(optional)]
    service: Option<String>,
}

#[derive(Clone, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "bindings/")]
pub struct ImageUpload {
    /// Base64-encoded image bytes.
    data: String,
    /// Deserialized from frontend but unused — PDS infers MIME type from bytes.
    #[allow(dead_code)]
    mime_type: String,
}

impl ImageUpload {
    /// The image's bytes, decoded from `data`.
    fn decoded(&self) -> Result<Vec<u8>, AppError> {
        use base64::Engine;

        base64::engine::general_purpose::STANDARD
            .decode(&self.data)
            .map_err(|e| AppError::BadRequest(format!("Invalid base64 image data: {e}")))
    }
}

/// One photo in an edit's `photoOrder`.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "bindings/")]
pub enum PhotoOrderEntry {
    /// An existing photo to keep, by its blob CID.
    Retained(String),
    /// The photo at this index in the request's `images`.
    New(usize),
}

#[derive(Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "bindings/")]
pub struct UpdateOccurrenceRequest {
    uri: String,
    latitude: f64,
    longitude: f64,
    #[ts(optional)]
    coordinate_uncertainty_in_meters: Option<i32>,
    /// See `CreateOccurrenceRequest::organism_quantity`. Omitting it clears the
    /// value on the record, so the edit form sends back the existing value.
    #[ts(optional)]
    organism_quantity: Option<String>,
    /// See `CreateOccurrenceRequest::organism_quantity_type`.
    #[ts(optional)]
    organism_quantity_type: Option<String>,
    #[ts(optional)]
    event_date: Option<String>,
    /// See `CreateOccurrenceRequest::external_records`. The edit form sends the
    /// full list back, so omitting it clears the entries on the record.
    #[ts(optional)]
    external_records: Option<Vec<ExternalRecordInput>>,
    /// Newly-added images to upload and attach, in addition to any retained ones.
    #[ts(optional)]
    images: Option<Vec<ImageUpload>>,
    /// Blob CIDs of existing media records to retain on the updated occurrence.
    /// Media whose CID is not in this list is dropped from the record. Ignored
    /// when `photoOrder` is sent.
    #[ts(optional)]
    retained_blob_cids: Option<Vec<String>>,
    /// The occurrence's photos after the edit, in order: each entry is an
    /// existing photo to keep, by blob CID, or one of `images`, by index.
    /// When sent, existing photos it leaves out are removed, and every entry
    /// of `images` must appear in it exactly once. Without it, retained photos
    /// keep their order and `images` follow them.
    #[ts(optional)]
    photo_order: Option<Vec<PhotoOrderEntry>>,
    /// License URI to apply to *newly-uploaded* media records on this edit.
    /// Retained media keep whatever license they were originally written with —
    /// silently rewriting historical metadata when a default changes would lose
    /// the user's intent at upload time.
    #[ts(optional)]
    license: Option<String>,
    #[ts(optional)]
    scientific_name: Option<String>,
    #[ts(optional)]
    taxon_rank: Option<String>,
    /// See `CreateOccurrenceRequest::kingdom`.
    #[ts(optional)]
    kingdom: Option<String>,
    /// See `CreateOccurrenceRequest::taxon_id`.
    #[ts(optional)]
    taxon_id: Option<String>,
    /// See `CreateOccurrenceRequest::occurrence_remarks`. Like the other
    /// fields, omitting it clears the remark (and deletes the record), so the
    /// edit form sends back the existing text.
    #[ts(optional)]
    occurrence_remarks: Option<String>,
    /// See `CreateOccurrenceRequest::event_remarks`.
    #[ts(optional)]
    event_remarks: Option<String>,
}

impl RemarkTexts for UpdateOccurrenceRequest {
    fn remark_text(&self, term: RemarkTerm) -> Option<&str> {
        match term {
            RemarkTerm::Occurrence => self.occurrence_remarks.as_deref(),
            RemarkTerm::Event => self.event_remarks.as_deref(),
        }
    }
}

/// Access to the remark text a create or edit request carries, per term.
trait RemarkTexts {
    fn remark_text(&self, term: RemarkTerm) -> Option<&str>;

    /// Every term's normalized text, validated before any PDS write.
    fn normalized_remarks(&self) -> Result<[(RemarkTerm, Option<&str>); 2], AppError> {
        let [a, b] = RemarkTerm::ALL;
        Ok([
            (a, remarks::normalize_text(a, self.remark_text(a))?),
            (b, remarks::normalize_text(b, self.remark_text(b))?),
        ])
    }
}

/// Create an occurrence.
///
/// Uploads any images to the caller's PDS, writes the occurrence record (plus
/// remark records for any notes), and, when `scientificName` is given, the
/// observer's own identification. The occurrence shows up in feeds once the
/// record reaches the firehose and is indexed. With `duplicateOf`, it shares
/// photos with one of the caller's existing occurrences instead of copying
/// them.
///
/// With an `rkey` the caller's repo already holds, the request is a retry:
/// it is applied to the existing occurrence like an edit, so the occurrence
/// ends up matching the request, and nothing is created twice. Photos already
/// on the occurrence are recognized by content and not uploaded again.
#[utoipa::path(
    post,
    path = "/api/occurrences",
    tag = "occurrences",
    request_body = CreateOccurrenceRequest,
    security(("session" = []), ("bearer" = [])),
    responses(
        (status = 200, description = "The record was written to the caller's PDS", body = RecordCreatedResponse),
        (status = 400, description = "A field failed validation", body = ErrorResponse),
        (status = 401, description = "Not signed in, or the session expired", body = ErrorResponse),
        (status = 403, description = "`duplicateOf` names someone else's occurrence", body = ErrorResponse),
        (status = 404, description = "`duplicateOf` names an occurrence that isn't indexed", body = ErrorResponse),
        (status = 409, description = "A retry's occurrence changed while it was being applied", body = ErrorResponse),
    )
)]
pub async fn create_occurrence(
    State(state): State<AppState>,
    user: AuthUser,
    Json(body): Json<CreateOccurrenceRequest>,
) -> Result<Json<RecordCreatedResponse>, AppError> {
    // Validate coordinates
    if !(-90.0..=90.0).contains(&body.latitude) || !(-180.0..=180.0).contains(&body.longitude) {
        return Err(AppError::BadRequest("Invalid coordinates".into()));
    }

    let license = match body.license {
        Some(ref license) => Some(validate_license(license)?),
        None => None,
    };
    let remark_texts = body.normalized_remarks()?;
    let client_rkey = upsert::parse_client_rkey(body.rkey.as_deref())?;
    let images = body.images.as_deref().unwrap_or(&[]);
    if let Some(order) = &body.photo_order {
        check_photo_order(order, images.len())?;
    }
    let duplicate_of = match &body.duplicate_of {
        Some(uri) => Some(own_occurrence_uri(uri, &user.did, "duplicate")?),
        None => {
            let names_retained = body
                .photo_order
                .iter()
                .flatten()
                .any(|entry| matches!(entry, PhotoOrderEntry::Retained(_)));
            if names_retained {
                return Err(AppError::BadRequest(
                    "Photo order names an existing photo, but duplicateOf is missing".into(),
                ));
            }
            None
        }
    };

    // Restore OAuth session for AT Protocol operations
    let (agent, did_parsed) = auth::require_agent(&state.oauth_client, &user.did).await?;

    // A retry finds the occurrence an earlier attempt wrote. Checked before
    // anything is uploaded or written, so a retry leaves nothing behind.
    if let Some(rkey) = &client_rkey {
        let at_uri = occurrence_at_uri(&user.did, rkey)?;
        if let Some(existing) = auth::find_at_record(&agent, did_parsed.clone(), &at_uri).await? {
            let retry = upsert::Retry {
                state: &state,
                agent: &agent,
                did: did_parsed,
                user_did: &user.did,
                body: &body,
                license,
                remark_texts,
                duplicate_of: duplicate_of.as_ref(),
                at_uri,
                rkey,
            };
            return retry.apply(existing).await.map(Json);
        }
    }

    // The photos of the occurrence being duplicated, which the new one may
    // share: looked up before anything is uploaded, so a source that can't be
    // read leaves nothing behind on the PDS.
    let source_photos = match &duplicate_of {
        Some(at_uri) => {
            let (_, _, photos) = load_existing_photos(&state, &agent, &did_parsed, at_uri).await?;
            photos
        }
        None => Vec::new(),
    };

    // Upload blobs and create media records on the PDS. The DB row will be
    // populated by the ingester when the firehose commit arrives; the
    // ingester resolves media strong refs back into blob entries
    // for the `associated_media` column.
    let (_blob_entries, new_media_refs) =
        upload_media_records(&agent, &user.did, images, license).await?;
    let media_refs =
        duplicated_media_refs(source_photos, new_media_refs, body.photo_order.as_deref());

    // Remarks are written before the occurrence that references them (see
    // `remarks`), and each names the occurrence as its subject, so the
    // occurrence's record key is chosen here (or by the client) rather than
    // by the PDS.
    let rkey = client_rkey.clone().unwrap_or_else(Tid::now_0);
    let occurrence_uri = format!("at://{}/{}/{}", user.did, OccurrenceRecord::NSID, rkey);
    let mut remark_ids = RemarkIds::default();
    let mut remark_uris = Vec::new();
    for (term, text) in remark_texts {
        let prepared = remarks::prepare(
            &agent,
            &user.did,
            &occurrence_uri,
            term,
            text,
            None,
            None,
            license,
        )
        .await?;
        remark_uris.extend(prepared.id.clone());
        remark_ids.set(term, prepared.id);
    }

    let record_value = build_occurrence_record_json(OccurrenceRecordFields {
        latitude: body.latitude,
        longitude: body.longitude,
        coordinate_uncertainty_in_meters: body.coordinate_uncertainty_in_meters,
        organism_quantity: body.organism_quantity.as_deref(),
        organism_quantity_type: body.organism_quantity_type.as_deref(),
        event_date: body.event_date.as_deref(),
        external_records: body.external_records.as_deref(),
        media_refs,
        remark_ids: &remark_ids,
    })?;

    // Create AT Protocol record. The firehose event that follows will trigger
    // observing-ingester to parse the same record into DB rows — we no longer
    // do that here, so there is a single writer for the occurrences and
    // associated media state.
    let resp = match auth::create_at_record_with_rkey(
        &agent,
        did_parsed.clone(),
        OccurrenceRecord::NSID,
        Some(rkey.as_str()),
        record_value,
    )
    .await
    {
        Ok(resp) => resp,
        // The record is there anyway: a concurrent attempt with the same key
        // got past the check above first, or this write reached the PDS but
        // its response didn't. Either way the identification, private data
        // and cross-post may still be missing, so finish as a retry would.
        // A concurrent attempt's photos and remarks stand; this attempt's are
        // left unreferenced.
        Err(e) if client_rkey.is_some() => {
            let at_uri = occurrence_at_uri(&user.did, &rkey)?;
            let Ok(Some(existing)) =
                auth::find_at_record(&agent, did_parsed.clone(), &at_uri).await
            else {
                return Err(e);
            };
            info!(uri = %occurrence_uri, "Occurrence created despite the failed write");
            let retry = upsert::Retry {
                state: &state,
                agent: &agent,
                did: did_parsed,
                user_did: &user.did,
                body: &body,
                license,
                remark_texts,
                duplicate_of: duplicate_of.as_ref(),
                at_uri,
                rkey: &rkey,
            };
            return retry.apply(existing).await.map(Json);
        }
        Err(e) => return Err(e),
    };

    let uri = resp.uri.to_string();
    let cid = resp.cid.as_ref().to_string();

    info!(uri = %uri, "Created occurrence (PDS); awaiting ingester for DB row");

    // Private location data is intentionally never written to the PDS, so the
    // ingester has no path to populate it. This is still the appview's job.
    if let Err(e) =
        observing_db::private_data::save(&state.pool, &uri, body.latitude, body.longitude, "open")
            .await
    {
        warn!(error = %e, "Failed to save private location data");
    }

    // Auto-create first identification if a scientific name was provided
    let mut identification_uri = None;
    if let Some(ref scientific_name) = body.scientific_name {
        if !scientific_name.is_empty() {
            identification_uri = create_auto_identification(
                &state,
                &agent,
                &user.did,
                scientific_name,
                body.taxon_rank.as_deref(),
                body.kingdom.as_deref(),
                body.taxon_id.as_deref(),
                &uri,
                &cid,
                Some(rkey.as_str()),
            )
            .await?;
        }
    }

    if body.crosspost_to_inaturalist == Some(true) {
        let awaits = written_records(&uri, remark_uris, identification_uri);
        queue_new_crosspost(
            &state,
            &user.did,
            &uri,
            &awaits,
            body.external_records.as_deref(),
        )
        .await;
    }

    Ok(Json(RecordCreatedResponse {
        success: true,
        uri,
        cid,
    }))
}

/// How long after creating an occurrence to start cross-posting it, so the
/// ingester has usually indexed it by then.
const NEW_CROSSPOST_DELAY: chrono::Duration = chrono::Duration::seconds(5);

/// The records a create request wrote that a cross-post reads: the
/// occurrence, its remarks, and the owner's identification, whose taxon is
/// the one posted. The worker waits for the ingester to index them all, since
/// it may do so in any order.
fn written_records(
    occurrence_uri: &str,
    remark_uris: Vec<String>,
    identification_uri: Option<String>,
) -> Vec<String> {
    std::iter::once(occurrence_uri.to_string())
        .chain(remark_uris)
        .chain(identification_uri)
        .collect()
}

/// Whether a new occurrence, with these `externalRecords` from its form, may be
/// cross-posted to iNaturalist: the rules for posting an existing one, for an
/// occurrence that is the user's own and has never been queued.
fn check_new_crosspost(
    user_did: &str,
    linked: bool,
    external_records: Option<&[ExternalRecordInput]>,
) -> Result<(), Refusal> {
    let entries: Vec<ExternalRecordEntry> = external_records
        .unwrap_or_default()
        .iter()
        .map(|record| ExternalRecordEntry {
            uri: record.uri.clone(),
            service: record.service.clone(),
        })
        .collect();
    guard::check(&CrosspostRequest {
        user_did,
        occurrence_did: user_did,
        linked,
        external_records: Some(&entries),
        crosspost_status: None,
        crosspost_uri: None,
    })
}

/// Queue a just-created occurrence for cross-posting to iNaturalist, once the
/// ingester has indexed `awaits`. Never fails the request: the occurrence is
/// saved, and the iNaturalist copy is a courtesy.
async fn queue_new_crosspost(
    state: &AppState,
    user_did: &str,
    occurrence_uri: &str,
    awaits: &[String],
    external_records: Option<&[ExternalRecordInput]>,
) {
    if state.inat.is_none() {
        info!(uri = %occurrence_uri, "Not cross-posting: iNaturalist cross-posting is off");
        return;
    }
    let linked =
        match observing_db::crossposts::get_account(&state.pool, user_did, crate::inat::SERVICE)
            .await
        {
            Ok(account) => account.is_some(),
            Err(e) => {
                warn!(uri = %occurrence_uri, error = %e, "Failed to look up iNaturalist account");
                return;
            }
        };
    if let Err(refusal) = check_new_crosspost(user_did, linked, external_records) {
        info!(uri = %occurrence_uri, refusal = ?refusal, "Not cross-posting new occurrence");
        return;
    }
    let start = chrono::Utc::now() + NEW_CROSSPOST_DELAY;
    match observing_db::crossposts::enqueue(
        &state.pool,
        occurrence_uri,
        crate::inat::SERVICE,
        user_did,
        awaits,
        Some(start),
    )
    .await
    {
        Ok(_) => info!(uri = %occurrence_uri, "Queued new occurrence for cross-posting"),
        Err(e) => {
            warn!(uri = %occurrence_uri, error = %e, "Failed to queue cross-post");
            return;
        }
    }
    let run = observing_tasks::Run {
        at: Some(start),
        ..Default::default()
    };
    // If this fails, the hourly backstop run picks it up.
    if let Err(e) = state
        .tasks
        .enqueue(observing_tasks::Task::InatCrossposts, run)
        .await
    {
        warn!(uri = %occurrence_uri, error = %e, "Failed to queue a cross-post run");
    }
}

/// Delete an occurrence.
///
/// Deletes the record from the caller's PDS. The indexed occurrence, along
/// with its identifications, comments, likes, and interactions, disappears
/// once the delete reaches the firehose.
#[utoipa::path(
    delete,
    path = "/api/occurrences/{uri}",
    tag = "occurrences",
    params(("uri" = String, Path, description = "AT URI of the occurrence (`at://...`), percent-encoded")),
    security(("session" = []), ("bearer" = [])),
    responses(
        (status = 200, description = "The record was deleted", body = SuccessResponse),
        (status = 400, description = "Invalid AT URI", body = ErrorResponse),
        (status = 401, description = "Not signed in, or the session expired", body = ErrorResponse),
        (status = 403, description = "The occurrence belongs to someone else", body = ErrorResponse),
    )
)]
pub async fn delete_occurrence(
    State(state): State<AppState>,
    user: AuthUser,
    Path(uri): Path<String>,
) -> Result<Json<SuccessResponse>, AppError> {
    let at_uri =
        AtUri::from_str(&uri).map_err(|_| AppError::BadRequest("Invalid AT URI".into()))?;

    if at_uri.authority().as_str() != user.did {
        return Err(AppError::Forbidden(
            "You can only delete your own records".into(),
        ));
    }

    // The user's remarks on this occurrence, looked up before the delete so
    // they can be removed after it (see `remarks` for the ordering).
    let remark_uris = observing_db::remarks::get_uris_for_subject(&state.pool, &uri, &user.did)
        .await
        .unwrap_or_else(|e| {
            warn!(error = %e, "Failed to look up remarks for deleted occurrence");
            Vec::new()
        });

    let (agent, did_parsed) = auth::require_agent(&state.oauth_client, &user.did).await?;
    let (collection, rkey) = auth::parse_collection_and_rkey(&at_uri)?;
    agent
        .api
        .com
        .atproto
        .repo
        .delete_record(
            atrium_api::com::atproto::repo::delete_record::InputData {
                collection,
                repo: atrium_api::types::string::AtIdentifier::Did(did_parsed),
                rkey,
                swap_commit: None,
                swap_record: None,
            }
            .into(),
        )
        .await
        .map_err(|e| {
            if matches!(e, atrium_api::xrpc::Error::Authentication(_)) {
                tracing::warn!(error = %e, "AT Protocol authentication failed (session expired)");
                AppError::Unauthorized
            } else {
                AppError::Internal(format!("Failed to delete record: {e}"))
            }
        })?;

    remarks::delete_unreferenced(&agent, &user.did, &remark_uris).await;

    // The firehose delete commit will trigger the ingester to remove the row
    // (and cascade to identifications/comments/likes/interactions via FK).
    Ok(Json(SuccessResponse { success: true }))
}

/// Update an occurrence.
///
/// Applies the edit on top of the record on the caller's PDS. The request is
/// the full new state of the fields it carries: omitted optional fields are
/// cleared, and existing media is kept only if its blob CID is listed in
/// `photoOrder` (or in `retainedBlobCids` when no `photoOrder` is sent), or if
/// observ.ing couldn't find its photo to show in the first place. Fields the
/// request has no counterpart for, such as
/// Darwin Core terms the form doesn't expose or fields another app wrote, are
/// kept as they were, and so is the record's original `createdAt`.
#[utoipa::path(
    put,
    path = "/api/occurrences",
    tag = "occurrences",
    request_body = UpdateOccurrenceRequest,
    security(("session" = []), ("bearer" = [])),
    responses(
        (status = 200, description = "The record was replaced", body = RecordCreatedResponse),
        (status = 400, description = "A field failed validation", body = ErrorResponse),
        (status = 401, description = "Not signed in, or the session expired", body = ErrorResponse),
        (status = 403, description = "The occurrence belongs to someone else", body = ErrorResponse),
    )
)]
pub async fn update_occurrence(
    State(state): State<AppState>,
    user: AuthUser,
    Json(body): Json<UpdateOccurrenceRequest>,
) -> Result<Json<RecordCreatedResponse>, AppError> {
    // Validate coordinates
    if !(-90.0..=90.0).contains(&body.latitude) || !(-180.0..=180.0).contains(&body.longitude) {
        return Err(AppError::BadRequest("Invalid coordinates".into()));
    }

    let license = match body.license {
        Some(ref license) => Some(validate_license(license)?),
        None => None,
    };
    let remark_texts = body.normalized_remarks()?;
    let new_images = body.images.as_deref().unwrap_or(&[]);
    if let Some(order) = &body.photo_order {
        check_photo_order(order, new_images.len())?;
    }

    let at_uri = own_occurrence_uri(&body.uri, &user.did, "edit")?;

    let (agent, did_parsed) = auth::require_agent(&state.oauth_client, &user.did).await?;

    // The existing PDS record: the edit is applied on top of it, and its
    // media strong refs are what retained photos point to. Its CID guards the
    // write below against a change made in the meantime.
    let (existing_value, existing_cid, existing_photos) =
        load_existing_photos(&state, &agent, &did_parsed, &at_uri).await?;

    let retained_cids = body.retained_blob_cids.clone().unwrap_or_default();

    // Upload new images, then place their strong refs among what was retained
    let (_new_blob_entries, new_media_refs) =
        upload_media_records(&agent, &user.did, new_images, license).await?;
    let media_refs = edited_media_refs(
        existing_photos,
        new_media_refs,
        &retained_cids,
        body.photo_order.as_deref(),
    );

    // Remarks: edit in place with putRecord, create when newly added, and
    // hold deletions until the occurrence write below has dropped the
    // reference. The PDS record's forward references are authoritative; the
    // indexed rows only tell us whether the text actually changed.
    let indexed_remarks =
        observing_db::remarks::get_for_occurrences(&state.pool, std::slice::from_ref(&body.uri))
            .await
            .unwrap_or_else(|e| {
                warn!(error = %e, "Failed to load indexed remarks; rewriting any present");
                Vec::new()
            });
    let mut remark_ids = RemarkIds::default();
    let mut remarks_to_delete = Vec::new();
    for (term, text) in remark_texts {
        let existing_id = existing_value
            .get(term.occurrence_field())
            .and_then(|v| v.as_str());
        let indexed = indexed_remarks
            .iter()
            .find(|r| r.dwc_term == term.dwc_term());
        let PreparedRemark { id, delete_after } = remarks::prepare(
            &agent,
            &user.did,
            &body.uri,
            term,
            text,
            existing_id,
            indexed,
            license,
        )
        .await?;
        remark_ids.set(term, id);
        remarks_to_delete.extend(delete_after);
    }

    // Keep the links cross-posting wrote, whatever the form sent.
    let crosspost_links =
        observing_db::crossposts::links_for_occurrence(&state.pool, &body.uri).await?;
    let merged_external_records;
    let external_records = if crosspost_links.is_empty() {
        body.external_records.as_deref()
    } else {
        merged_external_records =
            with_crosspost_links(body.external_records.as_deref(), &crosspost_links);
        Some(merged_external_records.as_slice())
    };

    let edited_value = build_occurrence_record_json(OccurrenceRecordFields {
        latitude: body.latitude,
        longitude: body.longitude,
        coordinate_uncertainty_in_meters: body.coordinate_uncertainty_in_meters,
        organism_quantity: body.organism_quantity.as_deref(),
        organism_quantity_type: body.organism_quantity_type.as_deref(),
        event_date: body.event_date.as_deref(),
        external_records,
        media_refs,
        remark_ids: &remark_ids,
    })?;
    let mut record_value = merge_edit_into_existing(existing_value, edited_value);

    // If a scientific name was provided and no existing identification from
    // this user already matches, a new identification follows the write
    // (mirrors the create flow). It supersedes whatever the record accepted.
    let new_identification = match body.scientific_name.as_deref().map(str::trim) {
        Some(trimmed) if !trimmed.is_empty() => {
            let existing_ids =
                observing_db::identifications::get_for_occurrence(&state.pool, &body.uri)
                    .await
                    .unwrap_or_default();
            let already_identified = existing_ids
                .iter()
                .any(|id| id.did == user.did && id.scientific_name == trimmed);
            (!already_identified).then_some(trimmed)
        }
        _ => None,
    };
    if new_identification.is_some() {
        clear_accepted_identification(&mut record_value);
    }

    // putRecord on the PDS, swapping on the fetched CID so a change made since
    // (by another app, or the iNat link-back) fails the edit rather than being
    // overwritten. The firehose commit that follows triggers the ingester to
    // refresh the occurrence row — the appview no longer writes directly to
    // that table, mirroring the create flow.
    let resp = auth::put_at_record(&agent, did_parsed, &at_uri, record_value, existing_cid).await?;

    let uri = resp.uri.clone();
    let cid = resp.cid.as_ref().to_string();

    info!(uri = %uri, "Updated occurrence (PDS); awaiting ingester for DB refresh");

    remarks::delete_unreferenced(&agent, &user.did, &remarks_to_delete).await;

    // Private location data is intentionally never written to the PDS, so the
    // ingester has no path to populate it. This is still the appview's job.
    if let Err(e) =
        observing_db::private_data::save(&state.pool, &uri, body.latitude, body.longitude, "open")
            .await
    {
        warn!(error = %e, "Failed to save private location data");
    }

    if let Some(scientific_name) = new_identification {
        create_auto_identification(
            &state,
            &agent,
            &user.did,
            scientific_name,
            body.taxon_rank.as_deref(),
            body.kingdom.as_deref(),
            body.taxon_id.as_deref(),
            &uri,
            &cid,
            None,
        )
        .await?;
    }

    Ok(Json(RecordCreatedResponse {
        success: true,
        uri,
        cid,
    }))
}

/// Upload each image as a blob, create a `bio.lexicons.temp.v0-1.media` record per
/// blob, and return `(blob_entries, media_refs)`, with one media ref per image
/// (`None` where its media record couldn't be created). The DB stores
/// blob entries for efficient image serving; the PDS occurrence record stores
/// strong refs to the media records under `media`. Media-record
/// creation failures are logged and skipped (blob already uploaded is retained
/// in DB).
async fn upload_media_records(
    agent: &AgentType,
    user_did: &str,
    images: &[ImageUpload],
    license: Option<&str>,
) -> Result<(Vec<BlobEntry>, Vec<Option<StrongRef>>), AppError> {
    // Check every photo before uploading any, so one that's too large doesn't
    // leave the photos ahead of it orphaned on the PDS.
    check_image_sizes(images)?;

    let mut blob_entries = Vec::with_capacity(images.len());
    let mut media_refs = Vec::with_capacity(images.len());

    for img in images {
        let bytes = img.decoded()?;
        let size = bytes.len();
        let blob_resp = agent
            .api
            .com
            .atproto
            .repo
            .upload_blob(bytes)
            .await
            .map_err(|e| upload_blob_error(e, user_did, size))?;

        // Destructure atrium's BlobRef to build the DB BlobEntry with concrete types.
        let (cid_str, mime_type) = match &blob_resp.blob {
            AtriumBlobRef::Typed(TypedBlobRef::Blob(blob)) => {
                (blob.r#ref.0.to_string(), blob.mime_type.clone())
            }
            AtriumBlobRef::Untyped(u) => (u.cid.clone(), u.mime_type.clone()),
        };
        blob_entries.push(BlobEntry {
            image: BlobImage {
                ref_: DbBlobRef::Link { link: cid_str },
                mime_type,
            },
            alt: None,
            license: license.map(str::to_string),
            media_uri: None,
        });

        // The media record still uses the raw atrium BlobRef value, which
        // serializes to the `{"$type": "blob", ref, mimeType, size}` shape
        // the PDS requires. Building the typed Media lexicon struct would
        // require converting atrium's BlobRef into jacquard's distinct
        // BlobRef type, so we stay in JSON for this single field.
        let blob_value = serde_json::to_value(&blob_resp.blob)
            .map_err(|e| AppError::Internal(format!("Failed to serialize blob: {e}")))?;
        let mut media_record_value = json!({
            "$type": MediaRecord::NSID,
            "image": blob_value,
        });
        if let Some(license) = license {
            media_record_value["license"] = serde_json::Value::String(license.to_string());
        }
        let did_for_media = atrium_api::types::string::Did::new(user_did.to_string())
            .map_err(|e| AppError::Internal(format!("Invalid DID: {e}")))?;
        let media_ref = match auth::create_at_record(
            agent,
            did_for_media,
            MediaRecord::NSID,
            media_record_value,
        )
        .await
        {
            Ok(media_resp) => {
                let media_uri = media_resp.uri.to_string();
                let media_cid = media_resp.cid.as_ref().to_string();
                match auth::build_strong_ref(&media_uri, &media_cid) {
                    Ok(strong_ref) => Some(strong_ref),
                    Err(e) => {
                        warn!(error = ?e, "Failed to build strong ref for media record");
                        None
                    }
                }
            }
            Err(e) => {
                warn!(error = ?e, "Failed to create media record");
                None
            }
        };
        media_refs.push(media_ref);
    }

    Ok((blob_entries, media_refs))
}

/// Reject the upload if any photo is over the media lexicon's per-photo cap.
fn check_image_sizes(images: &[ImageUpload]) -> Result<(), AppError> {
    for img in images {
        let size = base64_decoded_len(&img.data);
        if size > constants::MAX_IMAGE_BYTES {
            return Err(AppError::BadRequest(format!(
                "One photo is {}; each photo can be at most {} MB.",
                format_megabytes(size),
                constants::MAX_IMAGE_BYTES / 1_000_000,
            )));
        }
    }
    Ok(())
}

/// The number of bytes `b64` decodes to, worked out without decoding it.
/// Assumes the padded standard alphabet the upload decoder requires; anything
/// malformed is rejected when the data is actually decoded.
fn base64_decoded_len(b64: &str) -> usize {
    let padding = b64.bytes().rev().take_while(|&b| b == b'=').count();
    (b64.len() / 4 * 3).saturating_sub(padding)
}

/// Map a failed `uploadBlob` call to the error the user sees. A PDS answers a
/// blob over its own upload limit, which can be lower than ours, with a 413;
/// that gets a message the user can act on instead of a generic 500.
fn upload_blob_error(
    e: atrium_api::xrpc::Error<atrium_api::com::atproto::repo::upload_blob::Error>,
    user_did: &str,
    size: usize,
) -> AppError {
    match e {
        atrium_api::xrpc::Error::XrpcResponse(ref xrpc)
            if xrpc.status == axum::http::StatusCode::PAYLOAD_TOO_LARGE =>
        {
            // Worth knowing how often this happens: it's the case a limit
            // advertised by the PDS (describeServer) would catch earlier.
            warn!(did = user_did, size, "PDS rejected photo as too large");
            AppError::BadRequest(format!(
                "Your PDS rejected a {} photo as too large. Try a smaller photo.",
                format_megabytes(size),
            ))
        }
        e => AppError::Internal(format!("Failed to upload blob: {e}")),
    }
}

/// `bytes` in decimal megabytes to one decimal place, e.g. "6.2 MB".
fn format_megabytes(bytes: usize) -> String {
    format!("{:.1} MB", bytes as f64 / 1_000_000.0)
}

/// The record fields both the create and the edit path assemble before writing.
/// Grouped into a struct rather than passed positionally so adding a field
/// doesn't turn the call sites into a row of same-typed `Option<&str>`s.
struct OccurrenceRecordFields<'a> {
    latitude: f64,
    longitude: f64,
    coordinate_uncertainty_in_meters: Option<i32>,
    organism_quantity: Option<&'a str>,
    organism_quantity_type: Option<&'a str>,
    event_date: Option<&'a str>,
    external_records: Option<&'a [ExternalRecordInput]>,
    media_refs: Vec<StrongRef>,
    remark_ids: &'a RemarkIds,
}

/// The remark URIs an occurrence write references, per term.
#[derive(Debug, Default)]
struct RemarkIds {
    occurrence_remarks: Option<String>,
    event_remarks: Option<String>,
}

impl RemarkIds {
    fn set(&mut self, term: RemarkTerm, id: Option<String>) {
        match term {
            RemarkTerm::Occurrence => self.occurrence_remarks = id,
            RemarkTerm::Event => self.event_remarks = id,
        }
    }
}

/// Build the `bio.lexicons.temp.v0-1.occurrence` record body and serialize it
/// to JSON for the PDS write API. `media_refs` are attached via the typed
/// builder's `media` field. Defaults `eventDate` to now, and stamps a
/// `createdAt` field (the AT Protocol authoring time) so the firehose ingester
/// records when the post was authored on the PDS rather than when it was
/// ingested. `createdAt` is an app-specific extension, not part of the upstream
/// occurrence lexicon; see the matching handling in the identification path.
fn build_occurrence_record_json(
    fields: OccurrenceRecordFields<'_>,
) -> Result<serde_json::Value, AppError> {
    let OccurrenceRecordFields {
        latitude,
        longitude,
        coordinate_uncertainty_in_meters,
        organism_quantity,
        organism_quantity_type,
        event_date,
        external_records,
        media_refs,
        remark_ids,
    } = fields;
    let now = Datetime::now();
    let now_rfc3339 = now.as_str().to_string();
    let event_date_str = event_date.unwrap_or(&now_rfc3339);

    // Accept any Darwin Core eventDate the lexicon allows — a single date,
    // date-time, or interval (e.g. "1971", "1995-05-21/1995-05-23"). Validate
    // by expanding to a [start, end) range and reject only values we can't
    // recognize at all; the raw string is stored verbatim so ranges and
    // reduced precision round-trip to the PDS.
    if observing_db::processing::expand_event_date(event_date_str).is_none() {
        return Err(AppError::BadRequest("Invalid eventDate format".into()));
    }

    let media = if media_refs.is_empty() {
        None
    } else {
        Some(media_refs)
    };

    let external_records = match external_records {
        Some(inputs) => build_external_records(inputs)?,
        None => None,
    };

    let record = Occurrence::new()
        .decimal_latitude(SmolStr::from(latitude.to_string()))
        .decimal_longitude(SmolStr::from(longitude.to_string()))
        .coordinate_uncertainty_in_meters(
            coordinate_uncertainty_in_meters.unwrap_or(constants::DEFAULT_COORDINATE_UNCERTAINTY)
                as i64,
        )
        .event_date(SmolStr::from(event_date_str))
        .maybe_organism_quantity(
            organism_quantity
                .filter(|s| !s.is_empty())
                .map(SmolStr::from),
        )
        .maybe_organism_quantity_type(
            organism_quantity_type
                .filter(|s| !s.is_empty())
                .map(|s| OccurrenceOrganismQuantityType::from_value(SmolStr::from(s))),
        )
        .maybe_media(media)
        .maybe_external_records(external_records)
        .build();

    let mut record_value = auth::serialize_at_record(&record)?;

    // App-specific fields (not in upstream lexicon, stored as extra data in the
    // AT Protocol record). `createdAt` is the post authoring time; the ingester
    // reads it into `occurrences.created_at` (which the feed sorts by), falling
    // back to ingestion time only when it is absent.
    if let Some(obj) = record_value.as_object_mut() {
        obj.insert(
            "createdAt".to_string(),
            serde_json::json!(chrono::Utc::now().to_rfc3339()),
        );
        // Remark references are lexicon fields, but written by hand: the
        // generated struct serializes them as camelCase `…RemarksId`, while
        // the lexicon (and every other reader) spells them `…RemarksID` —
        // the same codegen gap `taxonID` has on identifications.
        for (term, id) in [
            (RemarkTerm::Occurrence, &remark_ids.occurrence_remarks),
            (RemarkTerm::Event, &remark_ids.event_remarks),
        ] {
            if let Some(id) = id {
                obj.insert(term.occurrence_field().to_string(), serde_json::json!(id));
            }
        }
    }

    Ok(record_value)
}

/// The media strong refs on an existing occurrence record, read from the
/// lexicon's `media` field, or from `associatedMedia` on records written
/// before the lexicon renamed it (the same fallback the ingester uses).
fn existing_media_refs(existing: &serde_json::Value) -> &[serde_json::Value] {
    existing
        .get("media")
        .or_else(|| existing.get("associatedMedia"))
        .and_then(|v| v.as_array())
        .map(Vec::as_slice)
        .unwrap_or_default()
}

/// Parse `uri` as one of `user_did`'s own occurrences, for a request to
/// `action` it: a request naming someone else's is refused.
/// The AT URI of the caller's occurrence at `rkey`.
fn occurrence_at_uri(user_did: &str, rkey: &Tid) -> Result<AtUri, AppError> {
    let uri = format!("at://{user_did}/{}/{rkey}", OccurrenceRecord::NSID);
    AtUri::from_str(&uri).map_err(|e| AppError::Internal(format!("Invalid occurrence URI: {e}")))
}

fn own_occurrence_uri(uri: &str, user_did: &str, action: &str) -> Result<AtUri, AppError> {
    let at_uri = AtUri::from_str(uri).map_err(|_| AppError::BadRequest("Invalid AT URI".into()))?;
    if at_uri.authority().as_str() != user_did {
        return Err(AppError::Forbidden(format!(
            "You can only {action} your own records"
        )));
    }
    if at_uri
        .collection()
        .is_none_or(|c| c.as_str() != OccurrenceRecord::NSID)
    {
        return Err(AppError::BadRequest(
            "URI does not reference an occurrence record".into(),
        ));
    }
    Ok(at_uri)
}

/// Fetch one of the caller's occurrences from their PDS, with its CID, and
/// pair the record's media refs with the blob CIDs of its indexed photos (see
/// [`existing_photos`]). The indexed row's photos each name the media record
/// they were resolved from, which maps blob CIDs to strong refs without a
/// fetch per photo.
async fn load_existing_photos(
    state: &AppState,
    agent: &AgentType,
    did: &atrium_api::types::string::Did,
    at_uri: &AtUri,
) -> Result<
    (
        serde_json::Value,
        Option<atrium_api::types::string::Cid>,
        Vec<ExistingPhoto>,
    ),
    AppError,
> {
    let (value, cid) = auth::get_at_record(agent, did.clone(), at_uri).await?;
    let row = observing_db::occurrences::get(&state.pool, at_uri.as_str())
        .await?
        .ok_or_else(|| AppError::NotFound("Occurrence not found".into()))?;
    let indexed = row.blob_entries();
    let photos = existing_photos(existing_media_refs(&value), &indexed, |uri| {
        fetch_media_blob_cid(agent, uri)
    })
    .await;
    Ok((value, cid, photos))
}

/// One of the existing record's media refs, with the blob CID of its photo
/// when it could be found.
struct ExistingPhoto {
    blob_cid: Option<String>,
    strong_ref: StrongRef,
}

/// Pair each of the existing record's media refs, in the record's order, with
/// its photo's blob CID. A ref is matched to its photo by the media record's
/// URI, which the indexed photos carry. A ref with no indexed photo naming it
/// may be one of the row's photos indexed before photos carried their URI:
/// it gets its blob CID from `fetch_blob_cid`, kept only if one of those
/// photos has it. Otherwise (a ref the ingester couldn't resolve, so a photo
/// the form didn't show) it's left without one.
async fn existing_photos<F, Fut>(
    existing_refs: &[serde_json::Value],
    indexed: &[BlobEntry],
    mut fetch_blob_cid: F,
) -> Vec<ExistingPhoto>
where
    F: FnMut(String) -> Fut,
    Fut: std::future::Future<Output = Option<String>>,
{
    // Blob CIDs of the photos indexed without their media record's URI.
    let unnamed: Vec<&str> = indexed
        .iter()
        .filter(|photo| photo.media_uri.is_none())
        .map(|photo| photo.image.ref_.cid())
        .collect();
    let mut photos = Vec::with_capacity(existing_refs.len());
    for value in existing_refs {
        let strong_ref = match StrongRef::deserialize(value) {
            Ok(strong_ref) => strong_ref,
            Err(e) => {
                warn!(error = %e, "Failed to parse existing strong ref; dropping");
                continue;
            }
        };
        let uri = strong_ref.uri.as_str();
        let indexed_cid = indexed
            .iter()
            .find(|photo| photo.media_uri.as_deref() == Some(uri))
            .map(|photo| photo.image.ref_.cid().to_string());
        let blob_cid = match indexed_cid {
            Some(cid) => Some(cid),
            None if unnamed.is_empty() => None,
            None => fetch_blob_cid(uri.to_string())
                .await
                .filter(|cid| unnamed.contains(&cid.as_str())),
        };
        if blob_cid.is_none() {
            warn!(uri, "Keeping a media ref whose photo couldn't be found");
        }
        photos.push(ExistingPhoto {
            blob_cid,
            strong_ref,
        });
    }
    photos
}

/// The media refs an edited record lists, in order.
///
/// With a `photo_order`, it gives the order and says which existing photos
/// stay; `new_refs[i]` is the ref for its `New(i)` entries (skipped when that
/// image's media record wasn't created). Without one, existing photos whose
/// blob CID is in `retained_cids` stay in the record's order, followed by the
/// new refs.
///
/// An existing ref without a blob CID is always kept: the edit form couldn't
/// show it, so the user didn't remove it. It keeps its place without a
/// `photo_order`, and follows every other photo with one, since the user
/// arranged only the photos they could see.
fn edited_media_refs(
    existing: Vec<ExistingPhoto>,
    mut new_refs: Vec<Option<StrongRef>>,
    retained_cids: &[String],
    photo_order: Option<&[PhotoOrderEntry]>,
) -> Vec<StrongRef> {
    let Some(order) = photo_order else {
        return existing
            .into_iter()
            .filter(|photo| {
                photo
                    .blob_cid
                    .as_ref()
                    .is_none_or(|cid| retained_cids.contains(cid))
            })
            .map(|photo| photo.strong_ref)
            .chain(new_refs.into_iter().flatten())
            .collect();
    };

    let (mut shown, hidden): (Vec<_>, Vec<_>) = existing
        .into_iter()
        .map(|photo| (photo.blob_cid, photo.strong_ref))
        .partition(|(cid, _)| cid.is_some());
    let mut refs = Vec::with_capacity(order.len() + hidden.len());
    for entry in order {
        let strong_ref = match entry {
            PhotoOrderEntry::Retained(cid) => shown
                .iter()
                .position(|(shown_cid, _)| shown_cid.as_ref() == Some(cid))
                .map(|i| shown.swap_remove(i).1),
            PhotoOrderEntry::New(i) => new_refs.get_mut(*i).and_then(Option::take),
        };
        refs.extend(strong_ref);
    }
    refs.extend(hidden.into_iter().map(|(_, strong_ref)| strong_ref));
    refs
}

/// The media refs a duplicate lists, in order: the source's photos that
/// `photo_order` keeps, by blob CID, with the new refs placed among them. Without
/// an order, every source photo, followed by the new refs.
///
/// Unlike an edit, a source ref without a blob CID is left out: the form
/// couldn't show it, so the user never chose to put it on the new occurrence.
fn duplicated_media_refs(
    source: Vec<ExistingPhoto>,
    new_refs: Vec<Option<StrongRef>>,
    photo_order: Option<&[PhotoOrderEntry]>,
) -> Vec<StrongRef> {
    let shown: Vec<ExistingPhoto> = source
        .into_iter()
        .filter(|photo| photo.blob_cid.is_some())
        .collect();
    match photo_order {
        Some(order) => edited_media_refs(shown, new_refs, &[], Some(order)),
        None => shown
            .into_iter()
            .map(|photo| photo.strong_ref)
            .chain(new_refs.into_iter().flatten())
            .collect(),
    }
}

/// Refuse a `photoOrder` that doesn't place each of the request's
/// `image_count` new photos exactly once. Checked before anything is
/// uploaded. A retained blob CID may repeat: the same photo added twice is
/// two media records with one blob, and each entry keeps one of them.
fn check_photo_order(order: &[PhotoOrderEntry], image_count: usize) -> Result<(), AppError> {
    let mut placed = vec![false; image_count];
    for entry in order {
        let PhotoOrderEntry::New(i) = entry else {
            continue;
        };
        match placed.get_mut(*i) {
            None => {
                return Err(AppError::BadRequest(format!(
                    "Photo order names new photo {i}, which isn't in images"
                )));
            }
            Some(true) => {
                return Err(AppError::BadRequest(format!(
                    "Photo order names new photo {i} more than once"
                )));
            }
            Some(seen) => *seen = true,
        }
    }
    if let Some(missing) = placed.iter().position(|seen| !seen) {
        return Err(AppError::BadRequest(format!(
            "Photo order leaves out new photo {missing}"
        )));
    }
    Ok(())
}

/// Fetch the `bio.lexicons.temp.v0-1.media` record at `uri` and return its
/// blob CID, or `None` if it can't be fetched or holds no image.
async fn fetch_media_blob_cid(agent: &AgentType, uri: String) -> Option<String> {
    let at_uri = AtUri::from_str(&uri).ok()?;
    let did = atrium_api::types::string::Did::new(at_uri.authority().as_str().to_string()).ok()?;
    match auth::get_at_record(agent, did, &at_uri).await {
        Ok((record, _)) => media_record_blob_cid(&record),
        Err(e) => {
            warn!(uri, error = ?e, "Failed to fetch media record");
            None
        }
    }
}

/// The blob CID of a `bio.lexicons.temp.v0-1.media` record's `image`.
fn media_record_blob_cid(record: &serde_json::Value) -> Option<String> {
    let blob_ref = DbBlobRef::deserialize(record.get("image")?.get("ref")?).ok()?;
    Some(blob_ref.cid().to_string())
}

/// Record keys the edit form owns. An edit replaces these wholesale (removing
/// any the form left empty); every other key on the existing record, such as
/// Darwin Core terms the form doesn't expose or fields another app wrote, is
/// left as it was. `associatedMedia` is the pre-rename spelling of `media`.
const EDIT_FORM_FIELDS: &[&str] = &[
    "decimalLatitude",
    "decimalLongitude",
    "coordinateUncertaintyInMeters",
    "eventDate",
    "organismQuantity",
    "organismQuantityType",
    "media",
    "associatedMedia",
    "externalRecords",
];

/// Apply an edit to the existing PDS record: the `edited` record (built from
/// the form by `build_occurrence_record_json`) overwrites the form-owned
/// fields, and everything else on `existing` is kept, including its original
/// `createdAt`. An `externalRecords` entry the edit keeps also keeps any keys
/// on it beyond the ones the form owns.
fn merge_edit_into_existing(
    existing: serde_json::Value,
    edited: serde_json::Value,
) -> serde_json::Value {
    let serde_json::Value::Object(mut edited) = edited else {
        return edited;
    };
    let mut merged = match existing {
        serde_json::Value::Object(existing) => existing,
        _ => serde_json::Map::new(),
    };
    if let (Some(existing), Some(edited)) = (
        merged.get("externalRecords"),
        edited.get_mut("externalRecords"),
    ) {
        keep_unmodeled_external_record_keys(existing, edited);
    }
    let remark_fields = RemarkTerm::ALL.map(RemarkTerm::occurrence_field);
    for key in EDIT_FORM_FIELDS.iter().chain(remark_fields.iter()) {
        merged.remove(*key);
    }
    for (key, value) in edited {
        if key == "createdAt" && merged.contains_key("createdAt") {
            continue;
        }
        merged.insert(key, value);
    }
    serde_json::Value::Object(merged)
}

/// Copy onto each edited `externalRecords` entry the keys its existing
/// counterpart (the entry with the same `uri`) has beyond the form's `uri` and
/// `service`, such as ones another app added.
fn keep_unmodeled_external_record_keys(
    existing: &serde_json::Value,
    edited: &mut serde_json::Value,
) {
    const FORM_OWNED: [&str; 2] = ["uri", "service"];
    let (Some(existing), Some(edited)) = (existing.as_array(), edited.as_array_mut()) else {
        return;
    };
    for entry in edited
        .iter_mut()
        .filter_map(serde_json::Value::as_object_mut)
    {
        let Some(previous) = existing
            .iter()
            .filter_map(serde_json::Value::as_object)
            .find(|previous| previous.get("uri") == entry.get("uri"))
        else {
            continue;
        };
        for (key, value) in previous {
            if !FORM_OWNED.contains(&key.as_str()) && !entry.contains_key(key) {
                entry.insert(key.clone(), value.clone());
            }
        }
    }
}

/// Remove the record's accepted identification: `acceptedIdentificationID`
/// and the `taxonID` the lexicon derives from it, which must appear together.
/// Called when an edit adds an identification for a different taxon, so the
/// record doesn't keep claiming to accept the one it replaced.
fn clear_accepted_identification(record: &mut serde_json::Value) {
    if let Some(obj) = record.as_object_mut() {
        obj.remove("taxonID");
        obj.remove("acceptedIdentificationID");
    }
}

/// Validate the submitted external records and turn them into the lexicon's
/// `#externalRecord` entries, or `None` when nothing survives (an empty array
/// would be written to the PDS as a meaningless `[]`).
///
/// Every limit here mirrors the lexicon, so a record we accept is one the PDS
/// will too. Schemes are deliberately narrower than the lexicon's "any URI":
/// the entries are shown to readers as links, and http(s)/at are the only
/// schemes this app renders or that an occurrence permalink realistically
/// uses — anything else is more likely a mistake (or a `javascript:` payload)
/// than a record reference. Blank URIs are dropped rather than rejected, since
/// the edit form can submit a half-typed row, and duplicates collapse.
fn build_external_records(
    inputs: &[ExternalRecordInput],
) -> Result<Option<Vec<ExternalRecord>>, AppError> {
    let mut records: Vec<ExternalRecord> = Vec::new();
    let mut seen: Vec<&str> = Vec::new();

    for input in inputs {
        let uri = input.uri.trim();
        if uri.is_empty() {
            continue;
        }
        if uri.len() > constants::MAX_EXTERNAL_RECORD_URI_LENGTH {
            return Err(AppError::BadRequest(format!(
                "External record URI must be at most {} characters",
                constants::MAX_EXTERNAL_RECORD_URI_LENGTH
            )));
        }
        if !is_supported_external_record_uri(uri) {
            return Err(AppError::BadRequest(format!(
                "External record URI must start with http://, https://, or at:// — got: {uri}"
            )));
        }
        if seen.contains(&uri) {
            continue;
        }
        seen.push(uri);

        let service = input
            .service
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        if let Some(service) = service {
            if service.len() > constants::MAX_EXTERNAL_RECORD_SERVICE_LENGTH {
                return Err(AppError::BadRequest(format!(
                    "External record service must be at most {} characters",
                    constants::MAX_EXTERNAL_RECORD_SERVICE_LENGTH
                )));
            }
        }

        if records.len() == constants::MAX_EXTERNAL_RECORDS {
            return Err(AppError::BadRequest(format!(
                "At most {} external records are allowed",
                constants::MAX_EXTERNAL_RECORDS
            )));
        }

        let parsed_uri = UriValue::new_owned(uri)
            .map_err(|_| AppError::BadRequest(format!("Invalid external record URI: {uri}")))?;

        records.push(
            ExternalRecord::new()
                .uri(parsed_uri)
                .maybe_service(service.map(|s| ExternalRecordService::from_value(SmolStr::from(s))))
                .build(),
        );
    }

    Ok((!records.is_empty()).then_some(records))
}

/// The submitted external records plus the links cross-posting has produced for
/// the occurrence, so an edit can't drop them. An edit form loaded before a
/// cross-post finished doesn't know about its link, and saving that form would
/// otherwise erase it.
fn with_crosspost_links(
    submitted: Option<&[ExternalRecordInput]>,
    links: &[CrosspostLink],
) -> Vec<ExternalRecordInput> {
    let mut records: Vec<ExternalRecordInput> = submitted
        .unwrap_or_default()
        .iter()
        .map(|record| ExternalRecordInput {
            uri: record.uri.clone(),
            service: record.service.clone(),
        })
        .collect();
    for link in links {
        if !records.iter().any(|r| r.uri.trim() == link.external_uri) {
            records.push(ExternalRecordInput {
                uri: link.external_uri.clone(),
                service: Some(link.service.clone()),
            });
        }
    }
    records
}

/// Whether a URI is one this app is willing to write as an external record.
/// See `build_external_records` for why the set is narrower than the lexicon's.
fn is_supported_external_record_uri(uri: &str) -> bool {
    ["http://", "https://", "at://"]
        .iter()
        .any(|scheme| uri.len() > scheme.len() && uri[..scheme.len()].eq_ignore_ascii_case(scheme))
}

/// Create an identification record on the PDS for the given occurrence. The
/// row in `identifications` is populated by the ingester when the firehose
/// event lands, so this function no longer writes directly to the local DB.
/// Jetstream delivers commits in repo order, so the preceding occurrence
/// upsert (needed to satisfy the FK on `identifications.subject_uri`) is
/// guaranteed to run first.
///
/// A new occurrence's first identification takes the occurrence's own record
/// key (`rkey`; keys are unique only within a collection), so a retried
/// create can tell whether an earlier attempt wrote it. Later ones pass
/// `None` and get a key from the PDS.
///
/// Returns the identification's AT URI, or `None` if writing it failed.
#[allow(clippy::too_many_arguments)]
async fn create_auto_identification(
    state: &AppState,
    agent: &AgentType,
    user_did: &str,
    scientific_name: &str,
    user_taxon_rank: Option<&str>,
    user_kingdom: Option<&str>,
    user_taxon_id: Option<&str>,
    occurrence_uri: &str,
    occurrence_cid: &str,
    rkey: Option<&str>,
) -> Result<Option<String>, AppError> {
    let id_value = auto_id::build_identification_record(
        state,
        scientific_name,
        user_taxon_rank,
        user_kingdom,
        user_taxon_id,
        occurrence_uri,
        occurrence_cid,
    )
    .await?;
    let id_did = atrium_api::types::string::Did::new(user_did.to_string())
        .map_err(|e| AppError::Internal(format!("Invalid DID: {e}")))?;
    match auth::create_at_record_with_rkey(
        agent,
        id_did,
        auto_id::identification_nsid(),
        rkey,
        id_value,
    )
    .await
    {
        Ok(id_resp) => {
            info!(uri = %id_resp.uri, "Auto-created identification (PDS); awaiting ingester");
            Ok(Some(id_resp.uri.to_string()))
        }
        Err(e) => {
            warn!(error = ?e, "Failed to auto-create identification");
            Ok(None)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input(uri: &str, service: Option<&str>) -> ExternalRecordInput {
        ExternalRecordInput {
            uri: uri.to_string(),
            service: service.map(str::to_string),
        }
    }

    /// The record the PDS receives carries the entries verbatim, with the
    /// service mapped onto the lexicon's known values where it matches one.
    #[test]
    fn builds_entries_with_and_without_a_service() {
        let records = build_external_records(&[
            input(
                "https://www.inaturalist.org/observations/123456789",
                Some("inaturalist"),
            ),
            input(
                "at://did:plc:other/app.gainforest.dwc.occurrence/3mu2",
                None,
            ),
        ])
        .expect("valid entries")
        .expect("some entries");

        assert_eq!(records.len(), 2);
        assert_eq!(
            records[0].uri.as_str(),
            "https://www.inaturalist.org/observations/123456789"
        );
        assert_eq!(
            records[0].service,
            Some(ExternalRecordService::Inaturalist),
            "a known value maps onto the enum variant rather than Other"
        );
        assert_eq!(records[1].service, None);
    }

    /// An unfamiliar service identifier is kept as-is: the lexicon says its
    /// known values are not exhaustive.
    #[test]
    fn keeps_an_unknown_service_verbatim() {
        let records = build_external_records(&[input(
            "https://observation.org/observation/1",
            Some("observation-org"),
        )])
        .expect("valid entry")
        .expect("some entries");

        assert_eq!(
            records[0].service,
            Some(ExternalRecordService::Other("observation-org".into()))
        );
    }

    fn link(uri: &str) -> CrosspostLink {
        CrosspostLink {
            service: "inaturalist".to_string(),
            external_uri: uri.to_string(),
        }
    }

    fn uris_and_services(records: &[ExternalRecordInput]) -> Vec<(&str, Option<&str>)> {
        records
            .iter()
            .map(|r| (r.uri.as_str(), r.service.as_deref()))
            .collect()
    }

    #[test]
    fn restores_a_crosspost_link_the_form_omitted() {
        let merged = with_crosspost_links(
            Some(&[input("https://bugguide.net/node/view/1", Some("bugguide"))]),
            &[link("https://www.inaturalist.org/observations/1")],
        );
        assert_eq!(
            uris_and_services(&merged),
            vec![
                ("https://bugguide.net/node/view/1", Some("bugguide")),
                (
                    "https://www.inaturalist.org/observations/1",
                    Some("inaturalist")
                ),
            ]
        );
    }

    #[test]
    fn restores_a_crosspost_link_when_the_form_sent_none() {
        let merged =
            with_crosspost_links(None, &[link("https://www.inaturalist.org/observations/1")]);
        assert_eq!(
            uris_and_services(&merged),
            vec![(
                "https://www.inaturalist.org/observations/1",
                Some("inaturalist")
            )]
        );
    }

    #[test]
    fn does_not_duplicate_a_crosspost_link_the_form_kept() {
        let merged = with_crosspost_links(
            Some(&[input(" https://www.inaturalist.org/observations/1 ", None)]),
            &[link("https://www.inaturalist.org/observations/1")],
        );
        assert_eq!(merged.len(), 1);
    }

    #[test]
    fn without_crosspost_links_the_submitted_records_pass_through() {
        let merged = with_crosspost_links(Some(&[input("https://example.org/1", None)]), &[]);
        assert_eq!(
            uris_and_services(&merged),
            vec![("https://example.org/1", None)]
        );
        assert!(with_crosspost_links(None, &[]).is_empty());
    }

    /// Nothing to write must stay absent rather than becoming `[]` on the
    /// record — an empty array is noise every reader would have to special-case.
    #[test]
    fn empty_input_produces_no_field() {
        assert!(build_external_records(&[]).expect("valid").is_none());
        assert!(build_external_records(&[input("   ", None)])
            .expect("blank rows are dropped, not rejected")
            .is_none());
    }

    /// A half-typed row from the edit form shouldn't fail the whole save, and
    /// the same link added twice collapses.
    #[test]
    fn drops_blanks_and_duplicates() {
        let records = build_external_records(&[
            input("https://bugguide.net/node/view/1", Some("bugguide")),
            input("", None),
            input("  https://bugguide.net/node/view/1  ", Some("bugguide")),
        ])
        .expect("valid entries")
        .expect("some entries");

        assert_eq!(records.len(), 1);
    }

    /// Both limits mirror the lexicon: exceeding either would have the PDS
    /// reject the whole record, so we fail early with a readable message.
    #[test]
    fn rejects_more_than_the_lexicon_allows() {
        let inputs: Vec<ExternalRecordInput> = (0..=constants::MAX_EXTERNAL_RECORDS)
            .map(|i| input(&format!("https://example.org/observations/{i}"), None))
            .collect();

        assert!(matches!(
            build_external_records(&inputs).expect_err("over the cap"),
            AppError::BadRequest(_)
        ));
    }

    #[test]
    fn rejects_an_over_long_uri() {
        let uri = format!(
            "https://example.org/{}",
            "a".repeat(constants::MAX_EXTERNAL_RECORD_URI_LENGTH)
        );
        assert!(matches!(
            build_external_records(&[input(&uri, None)]).expect_err("over the cap"),
            AppError::BadRequest(_)
        ));
    }

    /// Schemes outside http(s)/at are refused: the reader never renders them
    /// as a link, and `javascript:` has no business on a record.
    #[test]
    fn rejects_unsupported_schemes() {
        for uri in [
            "javascript:alert(1)",
            "data:text/html,hi",
            "www.inaturalist.org/observations/1",
            "ftp://example.org/1",
        ] {
            assert!(
                matches!(
                    build_external_records(&[input(uri, None)]),
                    Err(AppError::BadRequest(_))
                ),
                "{uri} should be rejected"
            );
        }
    }

    /// Remark references are written with the lexicon's `…RemarksID`
    /// casing — the generated struct alone would write `…RemarksId`, which no
    /// reader (ours included) would see.
    #[test]
    fn writes_remark_references_with_lexicon_casing() {
        let remark_ids = RemarkIds {
            occurrence_remarks: Some("at://did:plc:alice/bio.lexicons.temp.v0-1.remark/a".into()),
            event_remarks: None,
        };
        let record = build_occurrence_record_json(OccurrenceRecordFields {
            latitude: 37.7749,
            longitude: -122.4194,
            coordinate_uncertainty_in_meters: None,
            organism_quantity: None,
            organism_quantity_type: None,
            event_date: Some("2024-06-15"),
            external_records: None,
            media_refs: Vec::new(),
            remark_ids: &remark_ids,
        })
        .expect("valid record");

        assert_eq!(
            record["occurrenceRemarksID"],
            "at://did:plc:alice/bio.lexicons.temp.v0-1.remark/a"
        );
        assert!(record.get("eventRemarksID").is_none());
        assert!(record.get("occurrenceRemarksId").is_none());
    }

    fn edited_record() -> serde_json::Value {
        json!({
            "$type": "bio.lexicons.temp.v0-1.occurrence",
            "decimalLatitude": "1.5",
            "decimalLongitude": "2.5",
            "coordinateUncertaintyInMeters": 10,
            "eventDate": "2024-06-15",
            "createdAt": "2026-11-09T00:00:00+00:00",
        })
    }

    /// Fields the edit form doesn't own (Darwin Core terms it doesn't
    /// expose, or ones another app added) survive the edit.
    #[test]
    fn an_edit_keeps_fields_the_form_does_not_own() {
        let existing = json!({
            "$type": "bio.lexicons.temp.v0-1.occurrence",
            "decimalLatitude": "37.8",
            "decimalLongitude": "-122.2",
            "eventDate": "2024-06-14",
            "eventID": "at://did:plc:alice/bio.cuanto.survey/abc",
            "com.example.custom": { "keep": true },
        });

        let merged = merge_edit_into_existing(existing, edited_record());

        assert_eq!(
            merged["eventID"],
            "at://did:plc:alice/bio.cuanto.survey/abc"
        );
        assert_eq!(merged["com.example.custom"], json!({ "keep": true }));
        assert_eq!(merged["decimalLatitude"], "1.5");
        assert_eq!(merged["eventDate"], "2024-06-15");
    }

    /// `createdAt` is the authoring time the feed sorts by, so an edit
    /// leaves it alone.
    #[test]
    fn an_edit_keeps_the_original_created_at() {
        let existing = json!({ "createdAt": "2026-08-24T20:00:00.000Z" });

        let merged = merge_edit_into_existing(existing, edited_record());

        assert_eq!(merged["createdAt"], "2026-08-24T20:00:00.000Z");
    }

    #[test]
    fn an_edit_stamps_created_at_on_a_record_that_lacks_one() {
        let merged = merge_edit_into_existing(json!({}), edited_record());

        assert_eq!(merged["createdAt"], "2026-11-09T00:00:00+00:00");
    }

    /// A field the form owns but submitted empty is removed, not kept from
    /// the existing record.
    #[test]
    fn an_edit_removes_form_owned_fields_it_cleared() {
        let existing = json!({
            "organismQuantity": "3",
            "organismQuantityType": "individuals",
            "occurrenceRemarksID": "at://did:plc:alice/bio.lexicons.temp.v0-1.remark/a",
            "externalRecords": [{ "uri": "https://example.org/1" }],
            "media": [{ "uri": "at://x/bio.lexicons.temp.v0-1.media/a", "cid": "bafy" }],
        });

        let merged = merge_edit_into_existing(existing, edited_record());

        for key in [
            "organismQuantity",
            "organismQuantityType",
            "occurrenceRemarksID",
            "externalRecords",
            "media",
        ] {
            assert!(merged.get(key).is_none(), "{key} should be cleared");
        }
    }

    /// An `externalRecords` entry the edit keeps keeps the keys another app
    /// added to it. The lexicon's own `service` follows the form, so clearing
    /// it sticks, and an entry the form removed is gone with its keys.
    #[test]
    fn an_edit_keeps_unmodeled_keys_on_the_external_records_it_keeps() {
        let existing = json!({
            "externalRecords": [
                {
                    "uri": "https://example.org/1",
                    "service": "bugguide",
                    "com.example.note": "keep",
                },
                { "uri": "https://example.org/2", "com.example.note": "gone" },
            ],
        });
        let mut edited = edited_record();
        edited["externalRecords"] = json!([
            { "uri": "https://example.org/1" },
            { "uri": "https://example.org/3", "service": "inaturalist" },
        ]);

        let merged = merge_edit_into_existing(existing, edited);

        assert_eq!(
            merged["externalRecords"],
            json!([
                { "uri": "https://example.org/1", "com.example.note": "keep" },
                { "uri": "https://example.org/3", "service": "inaturalist" },
            ])
        );
    }

    /// A new identification supersedes the accepted one, so the pair that
    /// names it goes; nothing else does.
    #[test]
    fn clearing_the_accepted_identification_removes_both_halves_of_the_pair() {
        let mut record = json!({
            "taxonID": "https://www.gbif.org/species/5231190",
            "acceptedIdentificationID": {
                "uri": "at://did:plc:alice/bio.lexicons.temp.v0-1.identification/a",
                "cid": "bafy",
            },
            "eventID": "at://did:plc:alice/bio.cuanto.survey/abc",
        });

        clear_accepted_identification(&mut record);

        assert!(record.get("taxonID").is_none());
        assert!(record.get("acceptedIdentificationID").is_none());
        assert_eq!(
            record["eventID"],
            "at://did:plc:alice/bio.cuanto.survey/abc"
        );
    }

    /// Pre-#600 records carry media under `associatedMedia`; once an edit
    /// writes `media`, the stale legacy copy must not linger beside it.
    #[test]
    fn an_edit_drops_the_legacy_associated_media_field() {
        let existing = json!({
            "associatedMedia": [{ "uri": "at://x/bio.lexicons.temp.v0-1.media/a", "cid": "bafy" }],
        });
        let mut edited = edited_record();
        edited["media"] = json!([{ "uri": "at://x/bio.lexicons.temp.v0-1.media/b", "cid": "b2" }]);

        let merged = merge_edit_into_existing(existing, edited);

        assert!(merged.get("associatedMedia").is_none());
        assert_eq!(merged["media"][0]["cid"], "b2");
    }

    /// Every field the form writes must be listed as form-owned, or an edit
    /// that clears it would leave the old value behind on the record.
    #[test]
    fn every_field_the_form_writes_is_form_owned() {
        let remark_ids = RemarkIds {
            occurrence_remarks: Some("at://did:plc:alice/bio.lexicons.temp.v0-1.remark/a".into()),
            event_remarks: Some("at://did:plc:alice/bio.lexicons.temp.v0-1.remark/b".into()),
        };
        let media_ref = auth::build_strong_ref(
            "at://did:plc:alice/bio.lexicons.temp.v0-1.media/a",
            "bafkreibme22gw2h7y2h7tg2fhqotaqjucnbc24deqo72b6mkl2egezxhvy",
        )
        .expect("valid strong ref");
        let record = build_occurrence_record_json(OccurrenceRecordFields {
            latitude: 37.7749,
            longitude: -122.4194,
            coordinate_uncertainty_in_meters: Some(10),
            organism_quantity: Some("3"),
            organism_quantity_type: Some("individuals"),
            event_date: Some("2024-06-15"),
            external_records: Some(&[input("https://example.org/1", Some("inaturalist"))]),
            media_refs: vec![media_ref],
            remark_ids: &remark_ids,
        })
        .expect("valid record");

        let remark_fields = RemarkTerm::ALL.map(RemarkTerm::occurrence_field);
        for key in record.as_object().expect("an object").keys() {
            let key = key.as_str();
            assert!(
                ["$type", "createdAt"].contains(&key)
                    || EDIT_FORM_FIELDS.contains(&key)
                    || remark_fields.contains(&key),
                "{key} is written by the form but missing from EDIT_FORM_FIELDS"
            );
        }
    }

    /// Current records hold their media refs under the lexicon's `media`.
    #[test]
    fn reads_existing_media_refs_from_the_media_field() {
        let existing = json!({
            "media": [{ "uri": "at://x/bio.lexicons.temp.v0-1.media/a", "cid": "bafy" }],
        });

        let refs = existing_media_refs(&existing);

        assert_eq!(refs.len(), 1);
        assert_eq!(refs[0]["cid"], "bafy");
    }

    #[test]
    fn reads_existing_media_refs_from_the_legacy_field() {
        let existing = json!({
            "associatedMedia": [{ "uri": "at://x/bio.lexicons.temp.v0-1.media/a", "cid": "old" }],
        });

        let refs = existing_media_refs(&existing);

        assert_eq!(refs.len(), 1);
        assert_eq!(refs[0]["cid"], "old");
    }

    const MEDIA_A: &str = "at://did:plc:alice/bio.lexicons.temp.v0-1.media/a";
    const MEDIA_B: &str = "at://did:plc:alice/bio.lexicons.temp.v0-1.media/b";
    const MEDIA_C: &str = "at://did:plc:alice/bio.lexicons.temp.v0-1.media/c";
    const RECORD_CID: &str = "bafyreie5737gdxlw5i64vzichcalba3z2v5n6icifvx5xytvske7mr3hpm";

    fn media_ref(uri: &str) -> serde_json::Value {
        json!({ "uri": uri, "cid": RECORD_CID })
    }

    fn indexed_photo(blob_cid: &str, media_uri: Option<&str>) -> BlobEntry {
        BlobEntry {
            image: BlobImage {
                ref_: DbBlobRef::Link {
                    link: blob_cid.to_string(),
                },
                mime_type: "image/jpeg".to_string(),
            },
            alt: None,
            license: None,
            media_uri: media_uri.map(str::to_string),
        }
    }

    fn kept_uris(refs: &[StrongRef]) -> Vec<&str> {
        refs.iter().map(|r| r.uri.as_str()).collect()
    }

    /// A fetcher for tests that expect no media record to be fetched.
    async fn no_fetch(uri: String) -> Option<String> {
        panic!("unexpected fetch of {uri}");
    }

    /// The refs an edit without a `photoOrder` keeps of the existing ones.
    async fn kept_by_retained<F, Fut>(
        refs: &[serde_json::Value],
        indexed: &[BlobEntry],
        retained: &[String],
        fetch: F,
    ) -> Vec<StrongRef>
    where
        F: FnMut(String) -> Fut,
        Fut: std::future::Future<Output = Option<String>>,
    {
        let photos = existing_photos(refs, indexed, fetch).await;
        edited_media_refs(photos, Vec::new(), retained, None)
    }

    /// The issue's example: one of three refs never resolved, so the row
    /// holds two photos. Keeping both must not cost the record any ref.
    #[tokio::test]
    async fn an_edit_keeps_a_ref_that_never_resolved() {
        let refs = [media_ref(MEDIA_A), media_ref(MEDIA_B), media_ref(MEDIA_C)];
        let indexed = [
            indexed_photo("blob-a", Some(MEDIA_A)),
            indexed_photo("blob-c", Some(MEDIA_C)),
        ];
        let retained = ["blob-a".to_string(), "blob-c".to_string()];

        let kept = kept_by_retained(&refs, &indexed, &retained, |_| async { None }).await;

        assert_eq!(kept_uris(&kept), [MEDIA_A, MEDIA_B, MEDIA_C]);
    }

    #[tokio::test]
    async fn an_edit_drops_a_photo_left_out_of_the_retained_list() {
        let refs = [media_ref(MEDIA_A), media_ref(MEDIA_B)];
        let indexed = [
            indexed_photo("blob-a", Some(MEDIA_A)),
            indexed_photo("blob-b", Some(MEDIA_B)),
        ];
        let retained = ["blob-b".to_string()];

        let kept = kept_by_retained(&refs, &indexed, &retained, no_fetch).await;

        assert_eq!(kept_uris(&kept), [MEDIA_B]);
    }

    /// Matching is by URI, not position: a photo indexed out of the record's
    /// order, or a stale one no ref names, doesn't shift which ref is kept.
    #[tokio::test]
    async fn an_edit_matches_photos_to_refs_by_uri() {
        let refs = [media_ref(MEDIA_A), media_ref(MEDIA_B)];
        let indexed = [
            indexed_photo("blob-stale", Some(MEDIA_C)),
            indexed_photo("blob-b", Some(MEDIA_B)),
            indexed_photo("blob-a", Some(MEDIA_A)),
        ];
        let retained = ["blob-a".to_string()];

        let kept = kept_by_retained(&refs, &indexed, &retained, no_fetch).await;

        assert_eq!(kept_uris(&kept), [MEDIA_A]);
    }

    /// Rows indexed before photos carried their media URI are matched by
    /// fetching each media record for its blob CID.
    #[tokio::test]
    async fn an_edit_fetches_the_blob_cid_of_a_ref_with_no_indexed_uri() {
        let refs = [media_ref(MEDIA_A), media_ref(MEDIA_B)];
        let indexed = [indexed_photo("blob-a", None), indexed_photo("blob-b", None)];
        let retained = ["blob-b".to_string()];

        let kept = kept_by_retained(&refs, &indexed, &retained, |uri| async move {
            match uri.as_str() {
                MEDIA_A => Some("blob-a".to_string()),
                MEDIA_B => Some("blob-b".to_string()),
                _ => None,
            }
        })
        .await;

        assert_eq!(kept_uris(&kept), [MEDIA_B]);
    }

    /// A ref the ingester couldn't resolve has no photo in the row, so the
    /// form didn't show it. Its media record being fetchable now doesn't make
    /// leaving it out of the retained list a removal.
    #[tokio::test]
    async fn an_edit_keeps_a_ref_that_never_resolved_even_if_it_can_be_fetched_now() {
        let refs = [media_ref(MEDIA_A), media_ref(MEDIA_B)];
        let indexed = [indexed_photo("blob-a", Some(MEDIA_A))];
        let retained = ["blob-a".to_string()];

        let kept = kept_by_retained(&refs, &indexed, &retained, |_| async {
            Some("blob-b".to_string())
        })
        .await;

        assert_eq!(kept_uris(&kept), [MEDIA_A, MEDIA_B]);
    }

    const NEW_0: &str = "at://did:plc:alice/bio.lexicons.temp.v0-1.media/n0";
    const NEW_1: &str = "at://did:plc:alice/bio.lexicons.temp.v0-1.media/n1";

    fn strong_ref(uri: &str) -> StrongRef {
        auth::build_strong_ref(uri, RECORD_CID).expect("valid strong ref")
    }

    fn photo(uri: &str, blob_cid: Option<&str>) -> ExistingPhoto {
        ExistingPhoto {
            blob_cid: blob_cid.map(str::to_string),
            strong_ref: strong_ref(uri),
        }
    }

    fn retained(cid: &str) -> PhotoOrderEntry {
        PhotoOrderEntry::Retained(cid.to_string())
    }

    /// Without a `photoOrder`, an edit keeps today's order: existing photos
    /// as the record lists them, whatever order `retainedBlobCids` uses, and
    /// new photos after them.
    #[test]
    fn without_an_order_new_photos_follow_the_existing_ones() {
        let photos = vec![
            photo(MEDIA_A, Some("blob-a")),
            photo(MEDIA_B, Some("blob-b")),
        ];
        let retained = ["blob-b".to_string(), "blob-a".to_string()];

        let refs = edited_media_refs(photos, vec![Some(strong_ref(NEW_0))], &retained, None);

        assert_eq!(kept_uris(&refs), [MEDIA_A, MEDIA_B, NEW_0]);
    }

    #[test]
    fn an_order_moves_existing_photos_and_places_new_ones_among_them() {
        let photos = vec![
            photo(MEDIA_A, Some("blob-a")),
            photo(MEDIA_B, Some("blob-b")),
        ];
        let order = [
            retained("blob-b"),
            PhotoOrderEntry::New(0),
            retained("blob-a"),
        ];

        let refs = edited_media_refs(photos, vec![Some(strong_ref(NEW_0))], &[], Some(&order));

        assert_eq!(kept_uris(&refs), [MEDIA_B, NEW_0, MEDIA_A]);
    }

    /// The order alone says which existing photos stay.
    #[test]
    fn an_order_drops_existing_photos_it_leaves_out() {
        let photos = vec![
            photo(MEDIA_A, Some("blob-a")),
            photo(MEDIA_B, Some("blob-b")),
        ];
        let retained_cids = ["blob-a".to_string(), "blob-b".to_string()];
        let order = [retained("blob-b")];

        let refs = edited_media_refs(photos, Vec::new(), &retained_cids, Some(&order));

        assert_eq!(kept_uris(&refs), [MEDIA_B]);
    }

    /// Refs observ.ing couldn't show aren't in the order the user arranged, so
    /// they follow every photo that is.
    #[test]
    fn an_order_puts_refs_without_a_photo_last() {
        let photos = vec![
            photo(MEDIA_C, None),
            photo(MEDIA_A, Some("blob-a")),
            photo(MEDIA_B, Some("blob-b")),
        ];
        let order = [retained("blob-b"), retained("blob-a")];

        let refs = edited_media_refs(photos, Vec::new(), &[], Some(&order));

        assert_eq!(kept_uris(&refs), [MEDIA_B, MEDIA_A, MEDIA_C]);
    }

    /// A new photo whose media record couldn't be created is left out
    /// without shifting which ref the other `new` entries name.
    #[test]
    fn an_order_skips_a_new_photo_that_failed_to_upload() {
        let photos = vec![photo(MEDIA_A, Some("blob-a"))];
        let new = vec![None, Some(strong_ref(NEW_1))];
        let order = [
            PhotoOrderEntry::New(0),
            PhotoOrderEntry::New(1),
            retained("blob-a"),
        ];

        let refs = edited_media_refs(photos, new, &[], Some(&order));

        assert_eq!(kept_uris(&refs), [NEW_1, MEDIA_A]);
    }

    #[test]
    fn photo_order_entries_name_a_retained_cid_or_a_new_image() {
        let order: Vec<PhotoOrderEntry> =
            serde_json::from_value(json!([{ "retained": "blob-a" }, { "new": 0 }]))
                .expect("valid order");

        assert_eq!(order, [retained("blob-a"), PhotoOrderEntry::New(0)]);
    }

    #[test]
    fn accepts_an_order_naming_every_new_image_once() {
        let order = [
            PhotoOrderEntry::New(1),
            retained("blob-a"),
            PhotoOrderEntry::New(0),
        ];
        assert!(check_photo_order(&order, 2).is_ok());
    }

    /// The same photo added twice is two media records with one blob CID, so
    /// keeping both names that CID twice.
    #[test]
    fn an_order_keeps_each_of_two_photos_with_the_same_blob() {
        let photos = vec![
            photo(MEDIA_A, Some("blob-a")),
            photo(MEDIA_B, Some("blob-a")),
        ];
        let order = [retained("blob-a"), retained("blob-a")];

        assert!(check_photo_order(&order, 0).is_ok());
        let refs = edited_media_refs(photos, Vec::new(), &[], Some(&order));
        assert_eq!(kept_uris(&refs), [MEDIA_A, MEDIA_B]);
    }

    /// Without a `photoOrder`, a duplicate shares every photo of its source,
    /// in the source's order, followed by the photos uploaded for it.
    #[test]
    fn a_duplicate_shares_all_the_source_photos_by_default() {
        let photos = vec![
            photo(MEDIA_A, Some("blob-a")),
            photo(MEDIA_B, Some("blob-b")),
        ];

        let refs = duplicated_media_refs(photos, vec![Some(strong_ref(NEW_0))], None);

        assert_eq!(kept_uris(&refs), [MEDIA_A, MEDIA_B, NEW_0]);
    }

    /// A `photoOrder` picks which of the source's photos the duplicate
    /// shares and places the new ones among them.
    #[test]
    fn a_duplicate_shares_the_source_photos_its_order_names() {
        let photos = vec![
            photo(MEDIA_A, Some("blob-a")),
            photo(MEDIA_B, Some("blob-b")),
        ];
        let order = [PhotoOrderEntry::New(0), retained("blob-b")];

        let refs = duplicated_media_refs(photos, vec![Some(strong_ref(NEW_0))], Some(&order));

        assert_eq!(kept_uris(&refs), [NEW_0, MEDIA_B]);
    }

    /// A source ref the form couldn't show isn't carried onto the duplicate,
    /// with or without an order: an edit keeps one because the user didn't
    /// remove it, but here the user never chose it.
    #[test]
    fn a_duplicate_leaves_out_source_photos_the_form_could_not_show() {
        let photos = || vec![photo(MEDIA_A, Some("blob-a")), photo(MEDIA_B, None)];

        let refs = duplicated_media_refs(photos(), Vec::new(), None);
        assert_eq!(kept_uris(&refs), [MEDIA_A]);

        let refs = duplicated_media_refs(photos(), Vec::new(), Some(&[retained("blob-a")]));
        assert_eq!(kept_uris(&refs), [MEDIA_A]);
    }

    /// Duplicating is limited to the caller's own occurrences, as editing is.
    #[test]
    fn only_an_own_occurrence_can_be_duplicated() {
        let own = format!("at://did:plc:alice/{}/3abc", OccurrenceRecord::NSID);
        assert!(own_occurrence_uri(&own, "did:plc:alice", "duplicate").is_ok());

        match own_occurrence_uri(&own, "did:plc:bob", "duplicate") {
            Err(AppError::Forbidden(msg)) => {
                assert_eq!(msg, "You can only duplicate your own records")
            }
            other => panic!("expected Forbidden, got {other:?}"),
        }

        let media = "at://did:plc:alice/bio.lexicons.temp.v0-1.media/3abc";
        assert!(matches!(
            own_occurrence_uri(media, "did:plc:alice", "duplicate"),
            Err(AppError::BadRequest(_))
        ));
    }

    /// Each of these would upload a photo the record never names, or leave
    /// it unclear which photo goes where, so it's refused before uploading.
    #[test]
    fn rejects_an_order_that_does_not_place_each_photo_once() {
        let cases: [(&[PhotoOrderEntry], usize, &str); 3] = [
            (
                &[PhotoOrderEntry::New(1)],
                1,
                "Photo order names new photo 1, which isn't in images",
            ),
            (
                &[PhotoOrderEntry::New(0), PhotoOrderEntry::New(0)],
                1,
                "Photo order names new photo 0 more than once",
            ),
            (
                &[PhotoOrderEntry::New(0)],
                2,
                "Photo order leaves out new photo 1",
            ),
        ];
        for (order, image_count, expected) in cases {
            match check_photo_order(order, image_count) {
                Err(AppError::BadRequest(msg)) => assert_eq!(msg, expected),
                other => panic!("expected BadRequest for {order:?}, got {other:?}"),
            }
        }
    }

    /// The media record's blob CID, read from its `image` blob ref.
    #[test]
    fn reads_the_blob_cid_of_a_media_record() {
        let record = json!({
            "$type": "bio.lexicons.temp.v0-1.media",
            "image": {
                "$type": "blob",
                "ref": { "$link": "bafkreiblob" },
                "mimeType": "image/jpeg",
                "size": 1,
            },
        });

        assert_eq!(
            media_record_blob_cid(&record).as_deref(),
            Some("bafkreiblob")
        );
        assert_eq!(media_record_blob_cid(&json!({ "alt": "no image" })), None);
    }

    /// Scheme matching is case-insensitive, as URI schemes are.
    #[test]
    fn accepts_an_uppercase_scheme() {
        assert!(
            build_external_records(&[input("HTTPS://example.org/1", None)])
                .expect("valid entry")
                .is_some()
        );
    }

    fn image_of_size(bytes: usize) -> ImageUpload {
        use base64::Engine;
        ImageUpload {
            data: base64::engine::general_purpose::STANDARD.encode(vec![0u8; bytes]),
            mime_type: "image/jpeg".to_string(),
        }
    }

    /// Every padding case (none, one `=`, two `=`) lands on the exact length.
    #[test]
    fn base64_decoded_len_matches_the_decoded_bytes() {
        for len in 0..=12 {
            assert_eq!(base64_decoded_len(&image_of_size(len).data), len);
        }
    }

    /// The cap is inclusive, matching the lexicon's `maxSize`.
    #[test]
    fn accepts_a_photo_exactly_at_the_cap() {
        assert!(check_image_sizes(&[image_of_size(constants::MAX_IMAGE_BYTES)]).is_ok());
    }

    /// One oversized photo rejects the whole batch, wherever it sits in it.
    #[test]
    fn rejects_a_batch_holding_a_photo_over_the_cap() {
        let images = [
            image_of_size(1),
            image_of_size(constants::MAX_IMAGE_BYTES + 400_000),
        ];
        match check_image_sizes(&images) {
            Err(AppError::BadRequest(msg)) => {
                assert_eq!(
                    msg,
                    "One photo is 10.4 MB; each photo can be at most 10 MB."
                )
            }
            other => panic!("expected BadRequest, got {other:?}"),
        }
    }

    fn xrpc_error(
        status: u16,
    ) -> atrium_api::xrpc::Error<atrium_api::com::atproto::repo::upload_blob::Error> {
        atrium_api::xrpc::Error::XrpcResponse(atrium_api::xrpc::error::XrpcError {
            status: axum::http::StatusCode::from_u16(status).expect("valid status"),
            error: None,
        })
    }

    /// A PDS rejecting a blob over its own limit reaches the user as a
    /// message they can act on, not a generic server error.
    #[test]
    fn surfaces_a_pds_payload_too_large_rejection() {
        match upload_blob_error(xrpc_error(413), "did:plc:alice", 6_200_000) {
            AppError::BadRequest(msg) => assert_eq!(
                msg,
                "Your PDS rejected a 6.2 MB photo as too large. Try a smaller photo."
            ),
            other => panic!("expected BadRequest, got {other:?}"),
        }
    }

    #[test]
    fn other_upload_failures_stay_internal() {
        assert!(matches!(
            upload_blob_error(xrpc_error(500), "did:plc:alice", 1),
            AppError::Internal(_)
        ));
    }

    /// The identification has to be awaited: posting before it is indexed
    /// posts no taxon, and the observation is only posted once.
    #[test]
    fn a_new_crosspost_waits_for_every_record_the_request_wrote() {
        let occurrence = "at://did:plc:alice/bio.lexicons.temp.v0-1.occurrence/o";
        let remark = "at://did:plc:alice/bio.lexicons.temp.v0-1.remark/m";
        let identification = "at://did:plc:alice/bio.lexicons.temp.v0-1.identification/i";
        assert_eq!(
            written_records(
                occurrence,
                vec![remark.to_string()],
                Some(identification.to_string())
            ),
            [occurrence, remark, identification]
        );
        // With no identification written, the occurrence is still awaited.
        assert_eq!(written_records(occurrence, vec![], None), [occurrence]);
    }

    #[test]
    fn a_new_occurrence_may_be_crossposted_by_a_linked_user() {
        let records = [input("https://bugguide.net/node/view/1", None)];
        assert_eq!(
            check_new_crosspost("did:plc:alice", true, Some(&records)),
            Ok(())
        );
        assert_eq!(check_new_crosspost("did:plc:alice", true, None), Ok(()));
    }

    #[test]
    fn a_new_occurrence_is_not_crossposted_without_a_linked_account() {
        assert_eq!(
            check_new_crosspost("did:plc:alice", false, None),
            Err(Refusal::NotLinked)
        );
    }

    #[test]
    fn a_new_occurrence_that_names_an_inat_observation_is_not_crossposted() {
        let records = [input("https://www.inaturalist.org/observations/1", None)];
        assert_eq!(
            check_new_crosspost("did:plc:alice", true, Some(&records)),
            Err(Refusal::AlreadyOnInat)
        );
    }
}
