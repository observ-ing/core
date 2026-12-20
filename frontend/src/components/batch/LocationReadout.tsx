import { Box, Typography } from "@mui/material";
import { formatCoordinate } from "../../lib/utils";
import { monoStack } from "../../theme";

interface LocationReadoutProps {
  /** Bold label on the left, e.g. "New location". */
  label: string;
  latitude: number;
  longitude: number;
}

/**
 * Bold label with the picked point's coordinates in the mono stack, pushed to
 * opposite ends of one row. Sits above the "apply location" button in the
 * desktop batch editor and the phone location step so the readout stays in
 * step across both layouts.
 */
export function LocationReadout({ label, latitude, longitude }: LocationReadoutProps) {
  return (
    <Box sx={{ display: "flex", justifyContent: "space-between", gap: 1 }}>
      <Typography sx={{ fontWeight: 600 }}>{label}</Typography>
      <Typography variant="body2" sx={{ fontFamily: monoStack }}>
        {formatCoordinate(latitude)}, {formatCoordinate(longitude)}
      </Typography>
    </Box>
  );
}
