import { Box, Typography, Chip, Stack } from "@mui/material";
import type { TaxonDetail } from "../../services/types";
import { ConservationStatus } from "../common/ConservationStatus";
import { ExternalLinkChip } from "../common/ExternalLinkChip";
import { ImageWithSkeleton } from "../common/ImageWithSkeleton";
import { taxonNamePartFontStyle } from "../common/TaxonLink";
import { useOrderedTaxonNames } from "../../lib/taxonNames";
import { TAXON_HERO_IMAGE_RADIUS, TAXON_HERO_IMAGE_SIZE } from "./taxonLayout";

export interface TaxonHeroCardProps {
  taxon: TaxonDetail;
  /** Large hero image URL; the image card is omitted when absent. */
  heroUrl?: string | undefined;
}

/**
 * The taxon hero block: an optional 240×240 image card alongside the taxon's
 * names (in the viewer's order), conservation/extinct chips, observation count, and
 * Catalogue of Life/GBIF/Wikidata links. Rendered by the `TaxonDetailPanel` side panel.
 */
export function TaxonHeroCard({ taxon, heroUrl }: TaxonHeroCardProps) {
  const gbifUrl = taxon.gbifUrl;
  const wikidataUrl = taxon.wikidataUrl;
  // A Catalogue of Life taxon's taxonId is its catalogueoflife.org page.
  const colUrl = taxon.source === "col" ? taxon.taxonId : undefined;
  const { primary, secondary } = useOrderedTaxonNames(taxon.scientificName, taxon.commonName);

  return (
    <Stack
      direction={{ xs: "column", sm: "row" }}
      spacing={2}
      sx={{ alignItems: { xs: "stretch", sm: "flex-start" } }}
    >
      {heroUrl && (
        <ImageWithSkeleton
          src={heroUrl}
          alt={taxon.scientificName}
          objectFit="contain"
          sx={{
            width: TAXON_HERO_IMAGE_SIZE,
            height: TAXON_HERO_IMAGE_SIZE,
            maxWidth: "100%",
            flexShrink: 0,
            borderRadius: TAXON_HERO_IMAGE_RADIUS,
            border: 1,
            borderColor: "divider",
            boxShadow: (theme) => theme.palette.cardShadow["hero"],
            backgroundColor: (theme) => theme.palette.overlay["backdrop"],
            mx: { xs: "auto", sm: 0 },
          }}
        />
      )}
      <Box sx={{ flex: 1, minWidth: 0 }}>
        <Typography
          variant="h5"
          sx={{
            fontStyle: taxonNamePartFontStyle(primary, taxon.rank),
            color: "primary.main",
            fontSize: "1.875rem",
            lineHeight: 1.1,
            letterSpacing: "-0.01em",
          }}
        >
          {primary.text}
        </Typography>

        {secondary && (
          <Typography
            variant="h6"
            component="p"
            sx={{
              color: "text.secondary",
              fontStyle: taxonNamePartFontStyle(secondary, taxon.rank),
              mt: 0.75,
              fontSize: "1.2rem",
              fontWeight: 500,
            }}
          >
            {secondary.text}
          </Typography>
        )}

        {/* Conservation status + stats */}
        <Stack
          direction="row"
          spacing={1.5}
          sx={{
            alignItems: "center",
            mt: 2.5,
            flexWrap: "wrap",
          }}
        >
          {taxon.conservationStatus && (
            <ConservationStatus status={taxon.conservationStatus} showLabel />
          )}
          {taxon.extinct && <Chip label="Extinct" size="small" color="error" />}
          <Typography
            variant="body2"
            sx={{
              color: "text.secondary",
            }}
          >
            {taxon.observationCount} observation{taxon.observationCount !== 1 ? "s" : ""} on
            Observ.ing
            {taxon.numDescendants !== undefined && taxon.numDescendants > 0 && (
              <> &middot; {taxon.numDescendants.toLocaleString()} descendant taxa</>
            )}
          </Typography>
        </Stack>

        {/* External Links */}
        {(colUrl || gbifUrl || wikidataUrl) && (
          <Stack direction="row" spacing={1.25} sx={{ mt: 2, flexWrap: "wrap" }}>
            {colUrl && <ExternalLinkChip label="Catalogue of Life" href={colUrl} />}
            {gbifUrl && <ExternalLinkChip label="GBIF" href={gbifUrl} />}
            {wikidataUrl && <ExternalLinkChip label="Wikidata" href={wikidataUrl} />}
          </Stack>
        )}
      </Box>
    </Stack>
  );
}
