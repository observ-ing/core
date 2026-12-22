import { Typography, type TypographyProps } from "@mui/material";
import type { TaxonNamePart } from "../../lib/taxonNames";
import { taxonNamePartFontStyle } from "./TaxonLink";

type TaxonNameTextProps = {
  /** One of the names from `orderTaxonNames` / `useOrderedTaxonNames`. */
  name: TaxonNamePart;
  /** The taxon's rank, which decides whether a scientific name is italic. */
  rank?: string | undefined;
} & Omit<TypographyProps, "children">;

/**
 * One of a taxon's names (primary or secondary) as plain text, italic only
 * when it is a scientific name of an italicized rank. Size, weight and color
 * are the caller's, through the usual `Typography` props.
 */
export function TaxonNameText({ name, rank, sx, ...typographyProps }: TaxonNameTextProps) {
  return (
    <Typography
      {...typographyProps}
      sx={[{ fontStyle: taxonNamePartFontStyle(name, rank) }, ...(Array.isArray(sx) ? sx : [sx])]}
    >
      {name.text}
    </Typography>
  );
}
