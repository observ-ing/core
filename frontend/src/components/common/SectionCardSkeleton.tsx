import { Skeleton } from "@mui/material";
import { cardRadiusUnits } from "../../theme";

/**
 * Rounded-rectangle placeholder for a section card while its content is
 * loading. One place for the radius so skeletons stay in step with the real
 * section cards.
 */
export function SectionCardSkeleton({ height, mt }: { height: number; mt?: number }) {
  return (
    <Skeleton variant="rectangular" height={height} sx={{ mt, borderRadius: cardRadiusUnits }} />
  );
}
