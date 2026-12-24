import type { ReactNode } from "react";
import { Alert, type AlertColor } from "@mui/material";

interface AppBannerProps {
  /** Picks the icon, the fill and the color of the bottom border. */
  severity: AlertColor;
  children: ReactNode;
}

/**
 * Full-width, square-cornered strip for app-wide notices in the app shell
 * (the pre-release notice, `OfflineBanner`): centered text and a bottom border
 * in the severity's color.
 */
export function AppBanner({ severity, children }: AppBannerProps) {
  return (
    <Alert
      severity={severity}
      sx={{
        borderRadius: 0,
        py: 0.5,
        flexShrink: 0,
        borderBottom: 1,
        borderColor: `${severity}.main`,
        "& .MuiAlert-message": {
          width: "100%",
          textAlign: "center",
        },
      }}
    >
      {children}
    </Alert>
  );
}
