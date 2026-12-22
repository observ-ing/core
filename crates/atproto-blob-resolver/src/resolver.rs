//! DID resolution and blob fetching from AT Protocol PDS servers

use crate::error::{BlobResolverError, Result};
use atproto_identity::{Did, DidExt, DidMethod};
use jacquard_common::types::cid::IpldCid;
use jacquard_common::types::string::AtUri;
use reqwest::Client;
use sha2::{Digest, Sha256};
use std::str::FromStr;
use tracing::{debug, warn};

/// The largest blob [`BlobResolver::fetch_blob`] will read. Generous next to
/// the lexicons' own limits (10 MB for an observation photo); it exists so a
/// hostile PDS can't stream an unbounded body into memory.
pub const MAX_BLOB_BYTES: usize = 50 * 1024 * 1024;

/// Multihash code for sha2-256, the only hash atproto blob CIDs use.
const SHA2_256: u64 = 0x12;

/// A record as `com.atproto.repo.getRecord` returned it.
#[derive(Debug, Clone)]
pub struct FetchedRecord {
    /// CID of the version `value` is. The API lets a PDS leave it out.
    pub cid: Option<String>,
    /// The lexicon record body.
    pub value: serde_json::Value,
}

/// Resolves AT Protocol DIDs to PDS endpoints and fetches blobs
pub struct BlobResolver {
    client: Client,
}

impl BlobResolver {
    /// Create a new blob resolver
    pub fn new() -> Self {
        Self::with_client(Client::new())
    }

    /// Create a resolver using a caller-provided HTTP client — e.g. one
    /// configured with a request timeout. [`BlobResolver::new`] uses a default
    /// client with no timeout.
    pub fn with_client(client: Client) -> Self {
        Self { client }
    }

    /// Resolve a DID to its PDS URL.
    ///
    /// `did:plc` resolution (plc.directory lookup + `#atproto_pds` extraction) is
    /// delegated to [`atproto_identity::resolve_pds_endpoint`] — the same
    /// implementation `IdentityResolver` uses — so the logic lives in one place.
    /// `did:web` keeps the host-derived shortcut below.
    pub async fn resolve_pds_url(&self, did: &Did) -> Result<String> {
        match did.method() {
            Some(DidMethod::Plc(_)) => atproto_identity::resolve_pds_endpoint(&self.client, did)
                .await
                .ok_or_else(|| {
                    BlobResolverError::DidResolution(format!(
                        "could not resolve PDS endpoint for {}",
                        did.as_str()
                    ))
                }),
            Some(DidMethod::Web(host)) => self.resolve_web_did(did, host),
            None => Err(BlobResolverError::DidResolution(format!(
                "unsupported DID method: {did}"
            ))),
        }
    }

    /// Resolve a did:web: DID by constructing URL from the host portion.
    /// `host` is the method-specific identifier yielded by `DidMethod::Web`.
    fn resolve_web_did(&self, did: &Did, host: &str) -> Result<String> {
        let domain = host.replace("%3A", ":");
        let url = format!("https://{}", domain);
        debug!(did = %did, url = %url, "Resolved web DID");
        Ok(url)
    }

    /// Fetch a blob from a PDS server.
    ///
    /// The PDS is untrusted: the body is capped at [`MAX_BLOB_BYTES`] and must
    /// hash to `cid`, so a PDS can't serve different bytes than the record
    /// references. The returned content type is still whatever the PDS said.
    pub async fn fetch_blob(
        &self,
        pds_url: &str,
        did: &str,
        cid: &str,
    ) -> Result<(Vec<u8>, String)> {
        // Parse first so a malformed CID never costs a request.
        let expected = sha256_digest_of_cid(cid)?;

        let url = format!(
            "{}/xrpc/com.atproto.sync.getBlob?did={}&cid={}",
            pds_url,
            urlencoding::encode(did),
            urlencoding::encode(cid)
        );

        debug!(url = %url, "Fetching blob from PDS");

        let mut response = self.client.get(&url).send().await?;

        if !response.status().is_success() {
            warn!(status = %response.status(), url = %url, "Failed to fetch blob");
            return Err(BlobResolverError::DidResolution(format!(
                "PDS returned status {}",
                response.status()
            )));
        }

        let content_type = response
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("application/octet-stream")
            .to_string();

        if response
            .content_length()
            .is_some_and(|len| len > MAX_BLOB_BYTES as u64)
        {
            return Err(too_large());
        }
        let mut data = Vec::new();
        while let Some(chunk) = response.chunk().await? {
            if data.len() + chunk.len() > MAX_BLOB_BYTES {
                return Err(too_large());
            }
            data.extend_from_slice(&chunk);
        }

        if Sha256::digest(&data)[..] != expected[..] {
            return Err(BlobResolverError::InvalidBlob(format!(
                "bytes don't match CID {cid}"
            )));
        }

        debug!(
            size = data.len(),
            content_type = %content_type,
            "Fetched blob from PDS"
        );

        Ok((data, content_type))
    }

    /// Fetch a record from a PDS via `com.atproto.repo.getRecord`. Use
    /// [`BlobResolver::resolve_pds_url`] to obtain `pds_url` from a DID first.
    pub async fn fetch_record(
        &self,
        pds_url: &str,
        did: &str,
        collection: &str,
        rkey: &str,
    ) -> Result<FetchedRecord> {
        let url = format!(
            "{}/xrpc/com.atproto.repo.getRecord?repo={}&collection={}&rkey={}",
            pds_url.trim_end_matches('/'),
            urlencoding::encode(did),
            urlencoding::encode(collection),
            urlencoding::encode(rkey),
        );

        debug!(url = %url, "Fetching record from PDS");

        let response = self.client.get(&url).send().await?;

        if !response.status().is_success() {
            warn!(status = %response.status(), url = %url, "Failed to fetch record");
            return Err(BlobResolverError::RecordFetch(format!(
                "PDS returned status {}",
                response.status()
            )));
        }

        let mut body: serde_json::Value = response.json().await?;
        let value = body
            .get_mut("value")
            .map(serde_json::Value::take)
            .ok_or_else(|| {
                BlobResolverError::RecordFetch(
                    "getRecord response missing `value` field".to_string(),
                )
            })?;
        let cid = body
            .get("cid")
            .and_then(|cid| cid.as_str())
            .map(str::to_string);
        Ok(FetchedRecord { cid, value })
    }

    /// Fetch a record straight from its `at://…` URI: parse the URI, resolve
    /// the author's PDS, and [`fetch_record`](Self::fetch_record) it.
    ///
    /// Consolidates the parse-URI → resolve-DID → `getRecord` dance that every
    /// caller (the ingester's media resolver, backfill jobs) would otherwise
    /// repeat. URI/DID parse failures surface as
    /// [`BlobResolverError::RecordFetch`] / [`BlobResolverError::DidResolution`].
    pub async fn fetch_record_by_aturi(&self, at_uri: &str) -> Result<FetchedRecord> {
        let parsed = AtUri::from_str(at_uri)
            .map_err(|_| BlobResolverError::RecordFetch(format!("unparseable AT-URI: {at_uri}")))?;
        let (Some(collection), Some(rkey)) = (parsed.collection(), parsed.rkey()) else {
            return Err(BlobResolverError::RecordFetch(format!(
                "AT-URI missing collection/rkey: {at_uri}"
            )));
        };
        let authority = parsed.authority();
        let did = Did::new_owned(authority.as_str()).map_err(|e| {
            BlobResolverError::DidResolution(format!("unparseable DID in {at_uri}: {e}"))
        })?;
        let pds_url = self.resolve_pds_url(&did).await?;
        self.fetch_record(
            &pds_url,
            authority.as_str(),
            collection.as_str(),
            rkey.as_str(),
        )
        .await
    }
}

fn too_large() -> BlobResolverError {
    BlobResolverError::InvalidBlob(format!("larger than {MAX_BLOB_BYTES} bytes"))
}

/// The sha2-256 digest a blob CID commits to.
fn sha256_digest_of_cid(cid: &str) -> Result<Vec<u8>> {
    let parsed = IpldCid::try_from(cid)
        .map_err(|e| BlobResolverError::InvalidBlob(format!("unparseable CID {cid}: {e}")))?;
    let hash = parsed.hash();
    if hash.code() != SHA2_256 {
        return Err(BlobResolverError::InvalidBlob(format!(
            "CID {cid} isn't a sha2-256 hash"
        )));
    }
    Ok(hash.digest().to_vec())
}

impl Default for BlobResolver {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn web_did(s: &str) -> Did {
        Did::new_owned(s).expect("test fixture must parse")
    }

    #[test]
    fn test_resolve_web_did_simple_domain() {
        let resolver = BlobResolver::new();
        let did = web_did("did:web:example.com");
        let Some(DidMethod::Web(host)) = did.method() else {
            panic!("expected web method")
        };

        let result = resolver.resolve_web_did(&did, host).unwrap();
        assert_eq!(result, "https://example.com");
    }

    #[test]
    fn test_resolve_web_did_url_encoded_port() {
        let resolver = BlobResolver::new();
        let did = web_did("did:web:example.com%3A8080");
        let Some(DidMethod::Web(host)) = did.method() else {
            panic!("expected web method")
        };

        let result = resolver.resolve_web_did(&did, host).unwrap();
        assert_eq!(result, "https://example.com:8080");
    }

    /// CIDv1 (raw, sha2-256) of `b"hello world"`.
    const HELLO_CID: &str = "bafkreifzjut3te2nhyekklss27nh3k72ysco7y32koao5eei66wof36n5e";

    async fn pds_serving(body: Vec<u8>, content_type: &str) -> wiremock::MockServer {
        use wiremock::matchers::path;
        use wiremock::{Mock, ResponseTemplate};
        let server = wiremock::MockServer::start().await;
        Mock::given(path("/xrpc/com.atproto.sync.getBlob"))
            .respond_with(ResponseTemplate::new(200).set_body_raw(body, content_type))
            .mount(&server)
            .await;
        server
    }

    #[tokio::test]
    async fn fetch_blob_returns_bytes_matching_the_cid() {
        let server = pds_serving(b"hello world".to_vec(), "image/jpeg").await;
        let (data, content_type) = BlobResolver::new()
            .fetch_blob(&server.uri(), "did:plc:x", HELLO_CID)
            .await
            .unwrap();
        assert_eq!(data, b"hello world");
        assert_eq!(content_type, "image/jpeg");
    }

    #[tokio::test]
    async fn fetch_blob_rejects_bytes_not_matching_the_cid() {
        let server = pds_serving(b"<script>alert(1)</script>".to_vec(), "text/html").await;
        let err = BlobResolver::new()
            .fetch_blob(&server.uri(), "did:plc:x", HELLO_CID)
            .await
            .unwrap_err();
        assert!(matches!(err, BlobResolverError::InvalidBlob(_)), "{err}");
    }

    #[tokio::test]
    async fn fetch_blob_rejects_oversized_bodies() {
        let server = pds_serving(vec![0; MAX_BLOB_BYTES + 1], "image/jpeg").await;
        let err = BlobResolver::new()
            .fetch_blob(&server.uri(), "did:plc:x", HELLO_CID)
            .await
            .unwrap_err();
        assert!(matches!(err, BlobResolverError::InvalidBlob(_)), "{err}");
    }

    #[tokio::test]
    async fn fetch_blob_rejects_non_sha256_and_malformed_cids() {
        let resolver = BlobResolver::new();
        // Same digest under the sha2-512 multihash code; no request is made.
        for cid in [
            "bafkrgifzjut3te2nhyekklss27nh3k72ysco7y32koao5eei66wof36n5e",
            "not-a-cid",
        ] {
            let err = resolver
                .fetch_blob("http://127.0.0.1:9", "did:plc:x", cid)
                .await
                .unwrap_err();
            assert!(
                matches!(err, BlobResolverError::InvalidBlob(_)),
                "{cid}: {err}"
            );
        }
    }

    #[tokio::test]
    async fn unsupported_method_is_rejected() {
        // jacquard's Did accepts any syntactically valid method, so the
        // unsupported-method guard now lives in resolve_pds_url itself.
        let resolver = BlobResolver::new();
        let did = Did::new_owned("did:key:z6MkExample").expect("valid did syntax");
        let err = resolver.resolve_pds_url(&did).await.unwrap_err();
        assert!(matches!(err, BlobResolverError::DidResolution(_)));
    }
}
