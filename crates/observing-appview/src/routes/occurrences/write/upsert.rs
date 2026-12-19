//! A create request that names a record key the caller's repo already holds:
//! a retry of a create whose response never reached the client, possibly
//! after the client's draft changed. The request is applied to the existing
//! occurrence instead of creating another, so retrying is safe.

use jacquard_common::types::cid::IpldCid;
use jacquard_common::types::string::AtUri;
use jacquard_common::types::tid::Tid;
use observing_lexicons::com_atproto::repo::strong_ref::StrongRef;
use serde::Deserialize;
use std::str::FromStr;
use tracing::{info, warn};

use super::{
    auto_id, build_occurrence_record_json, check_image_sizes, clear_accepted_identification,
    create_auto_identification, edited_media_refs, existing_media_refs, fetch_media_blob_cid,
    load_existing_photos, merge_edit_into_existing, queue_new_crosspost, remarks,
    upload_media_records, with_crosspost_links, written_records, CreateOccurrenceRequest,
    ExistingPhoto, OccurrenceRecordFields, PhotoOrderEntry, PreparedRemark, RemarkIds, RemarkTerm,
};
use crate::auth;
use crate::error::AppError;
use crate::responses::RecordCreatedResponse;
use crate::state::{AgentType, AppState};

type Cid = atrium_api::types::string::Cid;

/// A create request whose record key already holds one of the caller's
/// occurrences, and everything `create_occurrence` validated of it.
pub(super) struct Retry<'a> {
    pub state: &'a AppState,
    pub agent: &'a AgentType,
    pub did: atrium_api::types::string::Did,
    pub user_did: &'a str,
    pub body: &'a CreateOccurrenceRequest,
    pub license: Option<&'static str>,
    pub remark_texts: [(RemarkTerm, Option<&'a str>); 2],
    pub duplicate_of: Option<&'a AtUri>,
    pub at_uri: AtUri,
    pub rkey: &'a Tid,
}

impl Retry<'_> {
    /// Bring the existing occurrence (`existing`, its value and CID as the
    /// PDS holds it) in line with the request, the way an edit would, and
    /// finish what an earlier attempt may not have: the owner's
    /// identification and the cross-post. Writes nothing the occurrence
    /// already has, so a retry of an unchanged request writes nothing at all.
    pub async fn apply(
        self,
        (existing, existing_cid): (serde_json::Value, Option<Cid>),
    ) -> Result<RecordCreatedResponse, AppError> {
        let body = self.body;
        let uri = self.at_uri.as_str().to_string();
        let images = body.images.as_deref().unwrap_or(&[]);

        // Photos: match each image to one the occurrence (or the occurrence
        // it duplicates) already has, by content, and upload only the rest.
        check_image_sizes(images)?;
        let image_cids = images
            .iter()
            .map(|image| image.decoded().map(|bytes| blob_cid(&bytes)))
            .collect::<Result<Vec<_>, _>>()?;
        let mut photos = self.existing_photos(&existing).await;
        let source_photos = match self.duplicate_of {
            Some(source) => {
                let (_, _, photos) =
                    load_existing_photos(self.state, self.agent, &self.did, source).await?;
                photos
                    .into_iter()
                    .filter(|photo| photo.blob_cid.is_some())
                    .collect()
            }
            None => Vec::new(),
        };
        let order = match &body.photo_order {
            Some(order) => order.clone(),
            None => {
                let source_cids: Vec<&str> = source_photos
                    .iter()
                    .filter_map(|photo| photo.blob_cid.as_deref())
                    .collect();
                default_photo_order(&source_cids, images.len())
            }
        };
        photos.extend(source_photos);
        let available: Vec<&str> = photos
            .iter()
            .filter_map(|photo| photo.blob_cid.as_deref())
            .collect();
        let plan = plan_retried_photos(&available, &order, &image_cids);
        let uploads: Vec<_> = plan.uploads.iter().map(|&i| images[i].clone()).collect();
        let (_, new_refs) =
            upload_media_records(self.agent, self.user_did, &uploads, self.license).await?;
        let media_refs = edited_media_refs(photos, new_refs, &[], Some(&plan.order));

        // Remarks, as an edit writes them.
        let indexed_remarks = observing_db::remarks::get_for_occurrences(
            &self.state.pool,
            std::slice::from_ref(&uri),
        )
        .await
        .unwrap_or_else(|e| {
            warn!(error = %e, "Failed to load indexed remarks; rewriting any present");
            Vec::new()
        });
        let mut remark_ids = RemarkIds::default();
        let mut remarks_to_delete = Vec::new();
        for (term, text) in self.remark_texts {
            let existing_id = existing
                .get(term.occurrence_field())
                .and_then(|v| v.as_str());
            let indexed = indexed_remarks
                .iter()
                .find(|r| r.dwc_term == term.dwc_term());
            let PreparedRemark { id, delete_after } = remarks::prepare(
                self.agent,
                self.user_did,
                &uri,
                term,
                text,
                existing_id,
                indexed,
                self.license,
            )
            .await?;
            remark_ids.set(term, id);
            remarks_to_delete.extend(delete_after);
        }

        // Keep the links cross-posting wrote, whatever the request sent.
        let crosspost_links =
            observing_db::crossposts::links_for_occurrence(&self.state.pool, &uri).await?;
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
            event_date: retried_event_date(body.event_date.as_deref(), &existing),
            external_records,
            media_refs,
            remark_ids: &remark_ids,
        })?;
        let mut record_value = merge_edit_into_existing(existing.clone(), edited_value);

        // The owner's identification, at the occurrence's own record key.
        let identification_uri = format!(
            "at://{}/{}/{}",
            self.user_did,
            auto_id::identification_nsid(),
            self.rkey
        );
        let identification_at_uri = AtUri::from_str(&identification_uri)
            .map_err(|e| AppError::Internal(format!("Invalid identification URI: {e}")))?;
        let existing_identification =
            auth::find_at_record(self.agent, self.did.clone(), &identification_at_uri).await?;
        let requested_taxon = body
            .scientific_name
            .as_deref()
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .map(|name| RequestedTaxon {
                name,
                kingdom: body.kingdom.as_deref().filter(|k| !k.is_empty()),
                taxon_id: body.taxon_id.as_deref().filter(|id| !id.is_empty()),
            });
        let identification = retried_identification(
            requested_taxon,
            existing_identification.as_ref().map(|(value, _)| value),
        );
        if identification != RetriedIdentification::Keep {
            clear_accepted_identification(&mut record_value);
        }

        // putRecord only when something changed, swapping on the fetched CID
        // so a change made since isn't overwritten.
        let cid = if record_value == existing {
            info!(uri = %uri, "Retried create matches the existing occurrence");
            existing_cid
                .ok_or_else(|| AppError::Internal("Existing occurrence has no CID".into()))?
                .as_ref()
                .to_string()
        } else {
            let resp = auth::put_at_record(
                self.agent,
                self.did.clone(),
                &self.at_uri,
                record_value,
                existing_cid,
            )
            .await?;
            info!(uri = %uri, "Applied retried create to the existing occurrence (PDS)");
            resp.cid.as_ref().to_string()
        };

        remarks::delete_unreferenced(self.agent, self.user_did, &remarks_to_delete).await;

        // As a create or an edit saves it: never written to the PDS, so the
        // ingester can't, and an earlier attempt may not have got this far.
        if let Err(e) = observing_db::private_data::save(
            &self.state.pool,
            &uri,
            body.latitude,
            body.longitude,
            "open",
        )
        .await
        {
            warn!(error = %e, "Failed to save private location data");
        }

        let identification_uri = match identification {
            RetriedIdentification::Keep => existing_identification.map(|_| identification_uri),
            RetriedIdentification::Create(name) => {
                create_auto_identification(
                    self.state,
                    self.agent,
                    self.user_did,
                    name,
                    body.taxon_rank.as_deref(),
                    body.kingdom.as_deref(),
                    body.taxon_id.as_deref(),
                    &uri,
                    &cid,
                    Some(self.rkey.as_str()),
                )
                .await?
            }
            RetriedIdentification::Rewrite(name) => {
                let value = auto_id::build_identification_record(
                    self.state,
                    name,
                    body.taxon_rank.as_deref(),
                    body.kingdom.as_deref(),
                    body.taxon_id.as_deref(),
                    &uri,
                    &cid,
                )
                .await?;
                let swap = existing_identification.and_then(|(_, cid)| cid);
                match auth::put_at_record(
                    self.agent,
                    self.did.clone(),
                    &identification_at_uri,
                    value,
                    swap,
                )
                .await
                {
                    Ok(_) => {
                        info!(uri = %identification_uri, "Rewrote identification (PDS)");
                        Some(identification_uri)
                    }
                    Err(e) => {
                        warn!(error = ?e, "Failed to rewrite identification");
                        None
                    }
                }
            }
        };

        // Queueing is a no-op for an occurrence already queued or posted.
        if body.crosspost_to_inaturalist == Some(true) {
            let remark_uris = [remark_ids.occurrence_remarks, remark_ids.event_remarks]
                .into_iter()
                .flatten()
                .collect();
            let awaits = written_records(&uri, remark_uris, identification_uri);
            queue_new_crosspost(
                self.state,
                self.user_did,
                &uri,
                &awaits,
                body.external_records.as_deref(),
            )
            .await;
        }

        Ok(RecordCreatedResponse {
            success: true,
            uri,
            cid,
        })
    }

    /// The existing occurrence's photos, each with its blob CID, read from
    /// the media records on the PDS: an occurrence just written may not be
    /// indexed yet. A photo whose blob CID can't be read is left out, unlike
    /// in an edit: every photo a retry keeps is in its request (or the
    /// occurrence it duplicates), so that one is uploaded again rather than
    /// kept beside its own copy, or kept after the request dropped it.
    async fn existing_photos(&self, existing: &serde_json::Value) -> Vec<ExistingPhoto> {
        let mut photos = Vec::new();
        for value in existing_media_refs(existing) {
            let strong_ref = match StrongRef::deserialize(value) {
                Ok(strong_ref) => strong_ref,
                Err(e) => {
                    warn!(error = %e, "Failed to parse existing strong ref; dropping");
                    continue;
                }
            };
            let uri = strong_ref.uri.to_string();
            let Some(blob_cid) = fetch_media_blob_cid(self.agent, uri.clone()).await else {
                warn!(uri = %uri, "Dropping a media ref whose photo couldn't be read");
                continue;
            };
            photos.push(ExistingPhoto {
                blob_cid: Some(blob_cid),
                strong_ref,
            });
        }
        photos
    }
}

/// The record key a create request chose, if any. It must be a TID, the key
/// type the occurrence lexicon declares.
pub(super) fn parse_client_rkey(rkey: Option<&str>) -> Result<Option<Tid>, AppError> {
    rkey.map(|rkey| Tid::new(rkey).map_err(|_| AppError::BadRequest("rkey must be a TID".into())))
        .transpose()
}

/// The CID the PDS gives a blob of these bytes: CIDv1, raw codec, SHA-256,
/// in base32. Lets a retry recognize a photo it already uploaded.
pub(super) fn blob_cid(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};

    // CIDv1, raw codec (0x55), then the multihash: SHA-256 (0x12), 32 bytes.
    let mut cid = vec![0x01, 0x55, 0x12, 0x20];
    cid.extend_from_slice(&Sha256::digest(bytes));
    IpldCid::try_from(cid.as_slice())
        .expect("a CIDv1 of a SHA-256 digest is well formed")
        .to_string()
}

/// How a retried create's photos map onto the photos already available to
/// it: the existing occurrence's, and the duplicated occurrence's when there
/// is one.
#[derive(Debug, PartialEq)]
struct PhotoPlan {
    /// The photo order to apply: each image matching an available photo
    /// becomes `Retained` by blob CID, and the rest `New(k)`, indexing
    /// `uploads`.
    order: Vec<PhotoOrderEntry>,
    /// Indices into the request's `images` still to upload, in `New(k)` order.
    uploads: Vec<usize>,
}

/// Plan a retried create's photos. `available` holds the blob CIDs of the
/// photos already available, once per photo; `image_cids[i]` is the blob CID
/// of the request's image `i`. Each available photo is claimed at most once,
/// in `order`, so an image added twice is reused once and uploaded once.
fn plan_retried_photos(
    available: &[&str],
    order: &[PhotoOrderEntry],
    image_cids: &[String],
) -> PhotoPlan {
    let mut unclaimed: Vec<&str> = available.to_vec();
    let mut claim = |cid: &str| match unclaimed.iter().position(|c| *c == cid) {
        Some(i) => {
            unclaimed.swap_remove(i);
            true
        }
        None => false,
    };
    let mut plan = PhotoPlan {
        order: Vec::with_capacity(order.len()),
        uploads: Vec::new(),
    };
    for entry in order {
        let planned = match entry {
            PhotoOrderEntry::Retained(cid) => {
                claim(cid);
                PhotoOrderEntry::Retained(cid.clone())
            }
            PhotoOrderEntry::New(i) => match image_cids.get(*i) {
                Some(cid) if claim(cid) => PhotoOrderEntry::Retained(cid.clone()),
                _ => {
                    plan.uploads.push(*i);
                    PhotoOrderEntry::New(plan.uploads.len() - 1)
                }
            },
        };
        plan.order.push(planned);
    }
    plan
}

/// The photo order a create request implies without a `photoOrder`: the
/// duplicated occurrence's photos, then the request's images.
fn default_photo_order(source_cids: &[&str], image_count: usize) -> Vec<PhotoOrderEntry> {
    source_cids
        .iter()
        .map(|cid| PhotoOrderEntry::Retained(cid.to_string()))
        .chain((0..image_count).map(PhotoOrderEntry::New))
        .collect()
}

/// What a retried create does with the owner's identification, which the
/// first attempt writes at the occurrence's record key.
#[derive(Debug, PartialEq)]
enum RetriedIdentification<'a> {
    /// Nothing to do: no name requested, or the existing one has it.
    Keep,
    /// The first attempt never wrote one.
    Create(&'a str),
    /// The draft's name changed since the first attempt.
    Rewrite(&'a str),
}

/// The taxon a retried create names for the owner's identification.
#[derive(Debug, Clone, Copy)]
struct RequestedTaxon<'a> {
    name: &'a str,
    /// The kingdom it was picked or typed with, if the request says.
    kingdom: Option<&'a str>,
    /// Its taxon URI, if the request says.
    taxon_id: Option<&'a str>,
}

/// Decide what a retry does with the identification, given the taxon the
/// request names and the identification record at the occurrence's key.
/// The same name is another taxon when the request's taxon ID, or without
/// one its kingdom, differs from the identification's: a homonym.
fn retried_identification<'a>(
    requested: Option<RequestedTaxon<'a>>,
    existing: Option<&serde_json::Value>,
) -> RetriedIdentification<'a> {
    let Some(requested) = requested else {
        return RetriedIdentification::Keep;
    };
    let Some(existing) = existing else {
        return RetriedIdentification::Create(requested.name);
    };
    let field = |key: &str| existing.get(key).and_then(|v| v.as_str());
    let same_taxon = match (requested.taxon_id, requested.kingdom) {
        (Some(taxon_id), _) => field("taxonID") == Some(taxon_id),
        (None, Some(kingdom)) => field("kingdom").is_some_and(|k| k.eq_ignore_ascii_case(kingdom)),
        (None, None) => true,
    };
    if field("scientificName") == Some(requested.name) && same_taxon {
        RetriedIdentification::Keep
    } else {
        RetriedIdentification::Rewrite(requested.name)
    }
}

/// The event date a retry writes. Without one, a create defaults to the time
/// of the request, so a retry keeps the date the first attempt wrote instead.
fn retried_event_date<'a>(
    requested: Option<&'a str>,
    existing: &'a serde_json::Value,
) -> Option<&'a str> {
    requested.or_else(|| existing.get("eventDate").and_then(|v| v.as_str()))
}

#[cfg(test)]
mod tests {
    use super::super::ExternalRecordInput;
    use super::*;
    use serde_json::json;

    use PhotoOrderEntry::{New, Retained};

    #[test]
    fn no_rkey_lets_the_server_choose() {
        assert!(parse_client_rkey(None).unwrap().is_none());
    }

    #[test]
    fn a_tid_rkey_is_used() {
        let rkey = parse_client_rkey(Some("3n4ntx7qqnr22")).unwrap();
        assert_eq!(rkey.unwrap().as_str(), "3n4ntx7qqnr22");
    }

    #[test]
    fn an_rkey_that_is_not_a_tid_is_refused() {
        for rkey in ["", "self", "3n4ntx7qqnr2", "not a tid at all"] {
            assert!(
                matches!(parse_client_rkey(Some(rkey)), Err(AppError::BadRequest(_))),
                "{rkey:?} should be refused"
            );
        }
    }

    /// Known CIDs of raw SHA-256 blocks.
    #[test]
    fn computes_the_cid_the_pds_gives_a_blob() {
        assert_eq!(
            blob_cid(b""),
            "bafkreihdwdcefgh4dqkjv67uzcmw7ojee6xedzdetojuzjevtenxquvyku"
        );
        assert_eq!(
            blob_cid(b"hello world"),
            "bafkreifzjut3te2nhyekklss27nh3k72ysco7y32koao5eei66wof36n5e"
        );
    }

    fn cids(cids: &[&str]) -> Vec<String> {
        cids.iter().map(|cid| cid.to_string()).collect()
    }

    /// The common retry: the same photos as the first attempt, all already
    /// on the record, so nothing is uploaded again.
    #[test]
    fn photos_already_on_the_record_are_reused() {
        let plan = plan_retried_photos(&["a", "b"], &[New(0), New(1)], &cids(&["a", "b"]));
        assert_eq!(
            plan,
            PhotoPlan {
                order: vec![Retained("a".into()), Retained("b".into())],
                uploads: vec![],
            }
        );
    }

    /// The draft gained a photo and lost one: the new one is uploaded, in
    /// its place in the order, and the removed one is left out.
    #[test]
    fn only_new_photos_are_uploaded() {
        let plan = plan_retried_photos(&["a", "b"], &[New(0), New(1)], &cids(&["c", "a"]));
        assert_eq!(
            plan,
            PhotoPlan {
                order: vec![New(0), Retained("a".into())],
                uploads: vec![0],
            }
        );
    }

    /// The same photo added twice is two media records; a record holding it
    /// once covers only one of them.
    #[test]
    fn an_available_photo_is_claimed_once() {
        let plan = plan_retried_photos(&["a"], &[New(0), New(1)], &cids(&["a", "a"]));
        assert_eq!(
            plan,
            PhotoPlan {
                order: vec![Retained("a".into()), New(0)],
                uploads: vec![1],
            }
        );
    }

    /// A duplicate's retained photos claim their match too, so an image of
    /// the same photo later in the order is uploaded.
    #[test]
    fn retained_entries_claim_their_photo() {
        let plan = plan_retried_photos(
            &["a", "b"],
            &[Retained("a".into()), New(0), New(1)],
            &cids(&["a", "b"]),
        );
        assert_eq!(
            plan,
            PhotoPlan {
                order: vec![Retained("a".into()), New(0), Retained("b".into())],
                uploads: vec![0],
            }
        );
    }

    #[test]
    fn the_default_order_puts_duplicated_photos_first() {
        assert_eq!(
            default_photo_order(&["a", "b"], 2),
            vec![Retained("a".into()), Retained("b".into()), New(0), New(1)]
        );
        assert_eq!(default_photo_order(&[], 1), vec![New(0)]);
    }

    fn identification(name: &str) -> serde_json::Value {
        json!({ "scientificName": name })
    }

    fn named(name: &str) -> RequestedTaxon<'_> {
        RequestedTaxon {
            name,
            kingdom: None,
            taxon_id: None,
        }
    }

    #[test]
    fn no_requested_name_keeps_the_identification() {
        assert_eq!(
            retried_identification(None, Some(&identification("Quercus"))),
            RetriedIdentification::Keep
        );
        assert_eq!(
            retried_identification(None, None),
            RetriedIdentification::Keep
        );
    }

    #[test]
    fn a_missing_identification_is_created() {
        assert_eq!(
            retried_identification(Some(named("Quercus")), None),
            RetriedIdentification::Create("Quercus")
        );
    }

    #[test]
    fn a_matching_identification_is_kept() {
        assert_eq!(
            retried_identification(Some(named("Quercus")), Some(&identification("Quercus"))),
            RetriedIdentification::Keep
        );
    }

    #[test]
    fn a_changed_name_rewrites_the_identification() {
        assert_eq!(
            retried_identification(
                Some(named("Quercus agrifolia")),
                Some(&identification("Quercus"))
            ),
            RetriedIdentification::Rewrite("Quercus agrifolia")
        );
    }

    /// The same name in another kingdom is another taxon: Morus the gannet,
    /// say, picked again as Morus the mulberry.
    #[test]
    fn a_changed_kingdom_rewrites_the_identification() {
        let existing = json!({ "scientificName": "Morus", "kingdom": "Animalia" });
        let requested = RequestedTaxon {
            kingdom: Some("Plantae"),
            ..named("Morus")
        };
        assert_eq!(
            retried_identification(Some(requested), Some(&existing)),
            RetriedIdentification::Rewrite("Morus")
        );
    }

    #[test]
    fn a_changed_taxon_id_rewrites_the_identification() {
        let existing = json!({
            "scientificName": "Morus",
            "kingdom": "Animalia",
            "taxonID": "https://www.gbif.org/species/2481"
        });
        let requested = RequestedTaxon {
            kingdom: Some("Plantae"),
            taxon_id: Some("https://www.gbif.org/species/2984543"),
            ..named("Morus")
        };
        assert_eq!(
            retried_identification(Some(requested), Some(&existing)),
            RetriedIdentification::Rewrite("Morus")
        );
    }

    /// A taxon ID names the taxon exactly, so the kingdom, which the
    /// identification may have taken from the taxonomy instead of the
    /// request, isn't compared when there is one.
    #[test]
    fn the_same_taxon_keeps_the_identification() {
        let existing = json!({
            "scientificName": "Morus",
            "kingdom": "Plantae",
            "taxonID": "https://www.gbif.org/species/2984543"
        });
        let by_id = RequestedTaxon {
            kingdom: Some("plantae"),
            taxon_id: Some("https://www.gbif.org/species/2984543"),
            ..named("Morus")
        };
        assert_eq!(
            retried_identification(Some(by_id), Some(&existing)),
            RetriedIdentification::Keep
        );
        let by_kingdom = RequestedTaxon {
            kingdom: Some("plantae"),
            ..named("Morus")
        };
        assert_eq!(
            retried_identification(Some(by_kingdom), Some(&existing)),
            RetriedIdentification::Keep
        );
    }

    fn record(event_date: Option<&str>, media_refs: Vec<StrongRef>) -> serde_json::Value {
        let remark_ids = RemarkIds {
            occurrence_remarks: Some(
                "at://did:plc:alice/bio.lexicons.temp.v0-1.remark/3n4ntx7qqnr23".into(),
            ),
            event_remarks: None,
        };
        let external_records = [ExternalRecordInput {
            uri: "https://www.inaturalist.org/observations/1".into(),
            service: Some("inaturalist".into()),
        }];
        build_occurrence_record_json(OccurrenceRecordFields {
            latitude: 37.7749,
            longitude: -122.4194,
            coordinate_uncertainty_in_meters: Some(12),
            organism_quantity: Some("3"),
            organism_quantity_type: Some("individuals"),
            event_date,
            external_records: Some(&external_records),
            media_refs,
            remark_ids: &remark_ids,
        })
        .unwrap()
    }

    fn media_ref() -> StrongRef {
        auth::build_strong_ref(
            "at://did:plc:alice/bio.lexicons.temp.v0-1.media/3n4ntx7qqnr24",
            "bafyreihdwdcefgh4dqkjv67uzcmw7ojee6xedzdetojuzjevtenxquvyku",
        )
        .unwrap()
    }

    /// A retry of an unchanged request rebuilds the record the PDS holds
    /// exactly, so it writes nothing. The PDS's copy is the first attempt's
    /// record after a round trip through `getRecord`'s value type; the retry
    /// comes later, with a later `createdAt` and, without an event date, a
    /// later default one.
    #[test]
    fn an_unchanged_retry_rebuilds_the_existing_record() {
        for event_date in [Some("2026-12-14"), None] {
            let first = record(event_date, vec![media_ref()]);
            let stored: atrium_api::types::Unknown = serde_json::from_value(first).unwrap();
            let existing = serde_json::to_value(&stored).unwrap();

            std::thread::sleep(std::time::Duration::from_millis(5));
            let retried = record(retried_event_date(event_date, &existing), vec![media_ref()]);

            assert_eq!(
                merge_edit_into_existing(existing.clone(), retried),
                existing,
                "event date {event_date:?}"
            );
        }
    }

    #[test]
    fn a_retry_without_an_event_date_keeps_the_first_one() {
        let existing = json!({ "eventDate": "2026-12-14T08:00:00Z" });
        assert_eq!(
            retried_event_date(None, &existing),
            Some("2026-12-14T08:00:00Z")
        );
        assert_eq!(
            retried_event_date(Some("2026-12-13"), &existing),
            Some("2026-12-13")
        );
    }
}
