use crate::types::UserPreferencesRow;

pub async fn get(
    executor: impl sqlx::PgExecutor<'_>,
    did: &str,
) -> Result<Option<UserPreferencesRow>, sqlx::Error> {
    sqlx::query_as!(
        UserPreferencesRow,
        r#"
        SELECT did, default_license, basemap, crosspost_inaturalist,
               crosspost_inaturalist_require_photos, scientific_name_first, updated_at
        FROM user_preferences
        WHERE did = $1
        "#,
        did,
    )
    .fetch_optional(executor)
    .await
}

/// Preferences to change. `None` leaves a preference as it is; `Some(None)`
/// clears it.
#[derive(Debug, Default)]
pub struct PreferencesUpdate<'a> {
    pub default_license: Option<Option<&'a str>>,
    pub basemap: Option<Option<&'a str>>,
    pub crosspost_inaturalist: Option<Option<bool>>,
    pub crosspost_inaturalist_require_photos: Option<Option<bool>>,
    pub scientific_name_first: Option<Option<bool>>,
}

pub async fn upsert(
    executor: impl sqlx::PgExecutor<'_>,
    did: &str,
    update: &PreferencesUpdate<'_>,
) -> Result<(), sqlx::Error> {
    // Each `$n` value comes with a `$n + 1` flag saying whether to set it. A new
    // row starts with NULL in the ones left unset, the same as cleared.
    sqlx::query!(
        r#"
        INSERT INTO user_preferences (
            did, default_license, basemap, crosspost_inaturalist,
            crosspost_inaturalist_require_photos, scientific_name_first
        )
        VALUES ($1, $2, $4, $6, $8, $10)
        ON CONFLICT (did) DO UPDATE SET
            default_license = CASE WHEN $3 THEN EXCLUDED.default_license
                ELSE user_preferences.default_license END,
            basemap = CASE WHEN $5 THEN EXCLUDED.basemap
                ELSE user_preferences.basemap END,
            crosspost_inaturalist = CASE WHEN $7 THEN EXCLUDED.crosspost_inaturalist
                ELSE user_preferences.crosspost_inaturalist END,
            crosspost_inaturalist_require_photos = CASE WHEN $9
                THEN EXCLUDED.crosspost_inaturalist_require_photos
                ELSE user_preferences.crosspost_inaturalist_require_photos END,
            scientific_name_first = CASE WHEN $11 THEN EXCLUDED.scientific_name_first
                ELSE user_preferences.scientific_name_first END,
            updated_at = NOW()
        "#,
        did,
        update.default_license.flatten(),
        update.default_license.is_some(),
        update.basemap.flatten(),
        update.basemap.is_some(),
        update.crosspost_inaturalist.flatten(),
        update.crosspost_inaturalist.is_some(),
        update.crosspost_inaturalist_require_photos.flatten(),
        update.crosspost_inaturalist_require_photos.is_some(),
        update.scientific_name_first.flatten(),
        update.scientific_name_first.is_some(),
    )
    .execute(executor)
    .await?;
    Ok(())
}
