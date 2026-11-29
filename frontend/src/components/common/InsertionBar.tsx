import { Box } from "@mui/material";

const barSx = { width: 4, borderRadius: 0.5, bgcolor: "primary.main" } as const;

/**
 * The green bar that marks where a dragged photo will land when reordering
 * (upload modal thumbnails, batch cards, the phone photo strip). Without
 * `side` it is an inline flex child that stretches to its row's height; with
 * `side` it overlays the edge of a positioned tile, straddling the gap to the
 * neighbouring tile.
 */
export function InsertionBar({ side }: { side?: "left" | "right" }) {
  return (
    <Box
      aria-hidden
      data-testid="photo-insertion-bar"
      sx={
        side
          ? { ...barSx, position: "absolute", top: 0, bottom: 0, [side]: -6 }
          : { ...barSx, alignSelf: "stretch" }
      }
    />
  );
}
