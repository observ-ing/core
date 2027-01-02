import { createTheme, type Theme, type PaletteMode } from "@mui/material/styles";

// Custom palette tokens so semantic colors live in one place instead of being
// duplicated as raw hex values in components.
declare module "@mui/material/styles" {
  interface Palette {
    placeholder: string;
    iucn: Record<string, string>;
    mapMarker: string;
    overlay: Record<string, string>;
    cardShadow: Record<string, string>;
  }
  interface PaletteOptions {
    placeholder?: string;
    iucn?: Record<string, string>;
    mapMarker?: string;
    overlay?: Record<string, string>;
    cardShadow?: Record<string, string>;
  }
}

// Map marker / uncertainty-circle color — same in both themes (it's a
// functional indicator, not a brand color, so it doesn't invert with the mode).
const mapMarkerColor = "#22c55e";

// Overlay chrome placed over photo/camera content (scrims, gradients, chips,
// badges). Black/white-alpha rather than a mode-aware color since these sit
// on top of photo content, not app background — mode-invariant like iucn/mapMarker.
const overlayColors: Record<string, string> = {
  scrim: "rgba(0, 0, 0, 0.9)",
  chip: "rgba(0, 0, 0, 0.4)",
  chipHover: "rgba(0, 0, 0, 0.6)",
  badge: "rgba(0, 0, 0, 0.65)",
  modalChip: "rgba(0, 0, 0, 0.7)",
  gradientTop: "linear-gradient(to bottom, rgba(0, 0, 0, 0.5), transparent)",
  gradientBottom: "linear-gradient(to top, rgba(0, 0, 0, 0.7), transparent)",
  captureRing: "rgba(255, 255, 255, 0.5)",
  backdrop: "#212121",
  caption: "#bdbdbd",
};

// Elevated photo/image card shadows — mode-invariant like overlay/iucn/mapMarker
// since these sit around photo content rather than app chrome.
const cardShadowColors: Record<string, string> = {
  hero: "0 2px 10px rgba(60, 50, 30, 0.08)",
  photo: "0 4px 12px rgba(0, 0, 0, 0.15)",
  selectBox: "0 0 3px rgba(0, 0, 0, 0.5)",
};

// Official IUCN Red List category colors — standardized by the IUCN,
// so they are mode-invariant and shared across light and dark themes.
const iucnColors: Record<string, string> = {
  EX: "#000000",
  EW: "#542344",
  CR: "#d81e05",
  EN: "#fc7f3f",
  VU: "#f9e814",
  NT: "#cce226",
  LC: "#60c659",
  DD: "#d1d1c6",
  NE: "#ffffff",
};

// Brand type stack: DM Sans for UI (geometric, friendly, reads well at every
// size), JetBrains Mono for data/numerals. System fonts remain as fallbacks.
const sansStack =
  '"DM Sans", -apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, Oxygen, Ubuntu, sans-serif';
export const monoStack = '"JetBrains Mono", ui-monospace, SFMono-Regular, Menlo, monospace';

const sharedConfig = {
  typography: {
    fontFamily: sansStack,
    h1: { fontSize: "1.5rem", fontWeight: 700, letterSpacing: "-0.02em" },
    h2: { fontSize: "1.25rem", fontWeight: 700, letterSpacing: "-0.01em" },
    h3: { fontSize: "1.1rem", fontWeight: 700 },
    h4: { fontSize: "1rem", fontWeight: 600 },
    h5: { fontSize: "0.95rem", fontWeight: 600 },
    h6: { fontSize: "0.875rem", fontWeight: 600 },
    subtitle1: { fontWeight: 600 },
    // Section headings (Section titles, "Recent Observations") sit in the
    // h4–h6 weight family rather than MUI's default 500.
    subtitle2: { fontWeight: 600 },
    body1: { fontSize: "1rem" },
    body2: { fontSize: "0.875rem" },
    caption: { fontSize: "0.75rem" },
    // Uppercase eyebrow label for small section headings (e.g. the taxon
    // tree's "Classification"). Caption-sized with caption's line height
    // rather than MUI's tall 2.66 default, so it sits in normal flow.
    overline: { fontSize: "0.75rem", fontWeight: 600, letterSpacing: "0.06em", lineHeight: 1.66 },
  },
  shape: {
    borderRadius: 8,
  },
};

const darkPalette = {
  mode: "dark" as const,
  primary: {
    // Muted mid-green accent. Toned down from the brighter #8ab87a so the mark
    // sits at the same visual weight as the lightened light-mode mark (#3a7d44)
    // rather than reading much lighter — while still holding enough contrast
    // against the dark background and the off-white text.
    main: "#5e9d5a",
    dark: "#4d8449",
    contrastText: "#0e0e0d",
  },
  background: {
    default: "#0e0e0d",
    paper: "#1a1a1a",
  },
  text: {
    primary: "#fafafa",
    secondary: "#999",
    // Also the app's tertiary text color (timestamps, captions, empty states),
    // so it holds WCAG AA contrast (4.5:1) — see index.test.ts.
    disabled: "#878787",
  },
  warning: {
    main: "#f59e0b",
  },
  error: {
    main: "#ef4444",
  },
  divider: "#333",
  placeholder: "#211f1b",
  iucn: iucnColors,
  mapMarker: mapMarkerColor,
  overlay: overlayColors,
  cardShadow: cardShadowColors,
};

const lightPalette = {
  mode: "light" as const,
  primary: {
    // Forest green — more ownable than the previous Material Design green.
    // Using the palette's lighter tone (#3a7d44) for the mark so it converges
    // in visual weight with the muted dark-mode accent (#5e9d5a), instead of
    // reading much darker. The deeper #1e5631 becomes the hover/pressed shade.
    main: "#3a7d44",
    dark: "#1e5631",
    contrastText: "#ffffff",
  },
  background: {
    // Warm bone paper, in keeping with the naturalist / field-guide feel.
    default: "#faf6ec",
    paper: "#ffffff",
  },
  text: {
    primary: "#1a1a18",
    secondary: "#5b5445",
    // Tertiary text too, so it holds AA contrast like the dark-mode token.
    disabled: "#6f6753",
  },
  warning: {
    main: "#b45309",
  },
  error: {
    main: "#b91c1c",
  },
  info: {
    // Outlined info chips ("Observer's ID", "New taxon") use this as text, and
    // MUI's default #0288d1 misses AA on the light surfaces. `light` and `dark`
    // are MUI's own, so the offline banner's tint stays as it was.
    light: "#03a9f4",
    main: "#026aa7",
    dark: "#01579b",
  },
  divider: "#e2dbca",
  placeholder: "#efe7d4",
  iucn: iucnColors,
  mapMarker: mapMarkerColor,
  overlay: overlayColors,
  cardShadow: cardShadowColors,
};

/**
 * The rounder "card" corner, in multiples of the base `shape.borderRadius`
 * (so `sx={{ borderRadius: cardRadiusUnits }}` resolves to the same 16px).
 * Shared by the outlined Paper/ListItemButton/Menu overrides below and by
 * hand-built card surfaces (batch cards, stat boxes, drop zones, card
 * skeletons) so they can't drift apart.
 */
export const cardRadiusUnits = 2;

// The theme-override form of the card corner for outlined Papers,
// ListItemButtons and popup Menus.
const cardRadiusStyle = ({ theme }: { theme: Theme }) => ({
  borderRadius: Number(theme.shape.borderRadius) * cardRadiusUnits,
});

const createAppTheme = (mode: PaletteMode): Theme => {
  const isDark = mode === "dark";
  const palette = isDark ? darkPalette : lightPalette;

  return createTheme({
    palette,
    ...sharedConfig,
    components: {
      MuiCssBaseline: {
        styleOverrides: {
          body: {
            scrollbarWidth: "none",
            "&::-webkit-scrollbar": { display: "none" },
          },
          "#root": {
            width: "100vw",
            // `dvh` follows a mobile browser's address bar as it shows and hides;
            // `vh` there is the height with the bar hidden, which pushes the
            // bottom of the app under the bar. `vh` stays as the fallback.
            height: ["100vh", "100dvh"],
            display: "flex",
            flexDirection: "column",
          },
          // JetBrains Mono is the brand's data/numerals typeface.
          "code, pre, kbd, samp": {
            fontFamily: monoStack,
          },
        },
      },
      MuiButton: {
        styleOverrides: {
          root: {
            textTransform: "none",
          },
        },
      },
      MuiTableCell: {
        styleOverrides: {
          head: { fontWeight: 600 },
          footer: { fontWeight: 600 },
        },
      },
      // Warm the loading shimmer to the bone palette (the default is a cool
      // black-alpha grey that clashes with the warm background). Rectangular
      // blocks share the theme corner radius instead of repeating
      // `borderRadius: 1` at each call site.
      MuiSkeleton: {
        styleOverrides: {
          root: ({ theme }) => ({
            backgroundColor: theme.palette.placeholder,
          }),
          rectangular: ({ theme }) => ({
            borderRadius: theme.shape.borderRadius,
          }),
        },
      },
      // A progress indicator has no accessible name of its own, so a bare
      // spinner reads as just "progressbar". Name them all here; a call site
      // that knows more passes its own `aria-label`, and a spinner beside text
      // that already says what is happening is `aria-hidden` instead.
      MuiCircularProgress: {
        defaultProps: { "aria-label": "Loading" },
      },
      MuiLinearProgress: {
        defaultProps: { "aria-label": "Loading" },
      },
      MuiTab: {
        styleOverrides: {
          root: {
            textTransform: "none",
          },
        },
      },
      MuiToggleButton: {
        styleOverrides: {
          root: {
            textTransform: "none",
          },
        },
      },
      // Outlined Papers (settings cards, docs link cards, the transparency
      // table) share one card radius — centralized here instead of repeating
      // `borderRadius: 2` at each call site.
      MuiPaper: {
        styleOverrides: {
          outlined: cardRadiusStyle,
        },
      },
      // Every ListItemButton in the app (nav rows, notification rows) rounds
      // its corners the same way — centralized here instead of repeating
      // `borderRadius: 2` at each call site.
      MuiListItemButton: {
        styleOverrides: {
          root: cardRadiusStyle,
        },
      },
      // Popup menus (account, record overflow, basemap) share the outlined card
      // radius — centralized here instead of repeating `borderRadius: 2` on
      // the TopBar menu paper only.
      MuiMenu: {
        styleOverrides: {
          paper: cardRadiusStyle,
        },
      },
      // Every dialog's action row (ConfirmDialog, LoginModal) uses the same
      // padding — centralized here instead of repeating `sx={{ px: 3, pb: 2 }}`
      // at each call site.
      MuiDialogActions: {
        styleOverrides: {
          root: ({ theme }) => ({
            paddingLeft: theme.spacing(3),
            paddingRight: theme.spacing(3),
            paddingBottom: theme.spacing(2),
          }),
        },
      },
    },
  });
};

export const darkTheme = createAppTheme("dark");
export const lightTheme = createAppTheme("light");
export const getTheme = (mode: PaletteMode): Theme => createAppTheme(mode);

// Default export for backwards compatibility
export default darkTheme;
