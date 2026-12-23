import { Box, CircularProgress } from "@mui/material";

interface PhotoBusyOverlayProps {
  /** Spinner size in px. Defaults to 32; the smaller phone grid tiles use 28. */
  size?: number;
}

/**
 * Dimmed scrim with a centered spinner, laid over a batch card's cover photo
 * while the photo is being read or uploaded. Fills its nearest positioned
 * ancestor and lets clicks and drags through to the photo beneath.
 */
export function PhotoBusyOverlay({ size = 32 }: PhotoBusyOverlayProps) {
  return (
    <Box
      sx={{
        position: "absolute",
        inset: 0,
        display: "flex",
        alignItems: "center",
        justifyContent: "center",
        bgcolor: (theme) => theme.palette.overlay["chip"],
        pointerEvents: "none",
      }}
    >
      <CircularProgress size={size} sx={{ color: "common.white" }} />
    </Box>
  );
}
