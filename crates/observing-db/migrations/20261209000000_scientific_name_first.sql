-- Whether taxon names are shown scientific name first, with the common name
-- beneath it (#1026). NULL means the user never chose, which clients treat as
-- false: common name first, falling back to the scientific name when a taxon
-- has no common name.
ALTER TABLE appview.user_preferences
    ADD COLUMN scientific_name_first BOOLEAN;
