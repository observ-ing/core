//! Collects Content-Security-Policy violation reports from browsers.
//!
//! The frontend's policy (see [`crate::middleware::FRONTEND_CSP`]) names this
//! endpoint. Reports are only logged: they're how we find out what the policy
//! would break before it's enforced.

use axum::body::Bytes;
use axum::http::StatusCode;
use serde_json::Value;
use tracing::warn;

/// Most of a report is the violation itself; anything larger is junk.
pub const MAX_REPORT_BYTES: usize = 16 * 1024;

/// Receive a CSP violation report.
///
/// Accepts both the legacy `report-uri` body (`application/csp-report`, one
/// `{"csp-report": {...}}` object) and the Reporting API body
/// (`application/reports+json`, an array of reports). Each violation is
/// logged; nothing is stored.
#[utoipa::path(
    post,
    path = "/api/csp-report",
    tag = "meta",
    request_body(content = Object, description = "A CSP violation report, as the browser sends it"),
    responses((status = 204, description = "The report was received"))
)]
pub async fn csp_report(body: Bytes) -> StatusCode {
    match serde_json::from_slice::<Value>(&body) {
        Ok(Value::Array(reports)) => reports.iter().for_each(log_violation),
        Ok(report) => log_violation(&report),
        Err(_) => warn!(bytes = body.len(), "Unparseable CSP report"),
    }
    StatusCode::NO_CONTENT
}

/// Log the fields that say what was blocked and where, under either format's
/// names (`csp-report` uses kebab-case, the Reporting API camelCase in `body`).
fn log_violation(report: &Value) {
    let violation = report
        .get("csp-report")
        .or_else(|| report.get("body"))
        .unwrap_or(report);
    let field = |legacy: &str, modern: &str| {
        violation
            .get(legacy)
            .or_else(|| violation.get(modern))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .chars()
            .take(500)
            .collect::<String>()
    };
    warn!(
        directive = %field("effective-directive", "effectiveDirective"),
        blocked = %field("blocked-uri", "blockedURL"),
        document = %field("document-uri", "documentURL"),
        source = %field("source-file", "sourceFile"),
        sample = %field("script-sample", "sample"),
        "CSP violation"
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn accepts_both_report_formats_and_junk() {
        let legacy = br#"{"csp-report":{"document-uri":"https://observ.ing/","effective-directive":"img-src","blocked-uri":"http://x.example/a.png"}}"#;
        let modern = br#"[{"type":"csp-violation","body":{"documentURL":"https://observ.ing/","effectiveDirective":"connect-src","blockedURL":"https://x.example"}}]"#;
        for body in [&legacy[..], &modern[..], b"not json"] {
            assert_eq!(
                csp_report(Bytes::from_static(body)).await,
                StatusCode::NO_CONTENT
            );
        }
    }
}
