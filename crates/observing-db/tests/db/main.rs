//! Database regression tests. One test binary for all of them, so they
//! share a single build and link; `common` is the scratch-database harness.

mod app_login_codes;
mod app_sessions;
mod common;
mod crosspost_awaits;
mod explore_feed;

mod identification_edits;
mod likes_per_record;
mod notification_dedupe;
mod occurrence_edits;
mod occurrence_versions;
mod profile_feed;
mod remarks;
mod user_preferences;
