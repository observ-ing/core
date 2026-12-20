import { alpha, type SxProps, type Theme } from "@mui/material/styles";
import { cardRadiusUnits } from "../../theme";

/** Header bar used by detail-page skeleton loaders (avatar + back-button row). */
export const detailHeaderSx = {
  p: 1.5,
  borderBottom: 1,
  borderColor: "divider",
  display: "flex",
  alignItems: "center",
} as const;

/** Inline glyph size for icons embedded in chips, small buttons and caption rows. */
export const miniIconSx = { fontSize: 14 } as const;

/** Large glyph for full-panel prompts (location permission, empty photo picker). */
export const heroIconSx = { fontSize: 48 } as const;

/** Glyph size for icons in caption/status rows (batch card status lines). */
export const captionIconSx = { fontSize: 16 } as const;

/** Glyph size for leading icons in section headers, detail rows and badges. */
export const rowIconSx = { fontSize: 18 } as const;

/** Font size for fine print smaller than `caption` (photo license credits, rank labels, `labelChipSx` badges). */
export const finePrintFontSize = "0.65rem";

/** Secondary-line font size on the phone batch screens (row labels, subtitles, tab captions). */
export const phoneCaptionFontSize = 13;

/** Title text in the phone batch top bars (step header, selection-mode bar). */
export const phoneBarTitleSx = { fontWeight: 700, fontSize: 17 } as const;

/** Bold weight for top-level page titles (`h5` headings that name the page: Settings, Notifications, batch uploader steps). */
export const pageTitleSx = { fontWeight: 700 } as const;

/** Bold weight for `h6` headings that title a panel or card (batch editor panel, empty drop zone, landing feature cards). */
export const panelTitleSx = { fontWeight: 700 } as const;

/** Dashed frame for the empty-batch photo drop zone (desktop drop target, phone start screen). Callers add spacing, fill and the hover/drag border color. */
export const dropZoneFrameSx = {
  display: "flex",
  flexDirection: "column",
  alignItems: "center",
  textAlign: "center",
  border: 2,
  borderStyle: "dashed",
  borderColor: "divider",
  borderRadius: cardRadiusUnits,
} as const;

/** Pill-ish corner radius shared by the header action buttons (nav links, "Log in", "Add observation"). */
export const pillButtonSx = { borderRadius: 2 } as const;

/** The header's bold primary call-to-action buttons ("Log in", "Add observation"). Pair with `variant="contained"` and `disableElevation`. */
export const headerCtaSx = { ...pillButtonSx, fontWeight: 700, whiteSpace: "nowrap" } as const;

/** Dark pill used for count badges overlaid on photos (batch card, phone grid/editor). Callers add position and padding. */
export const overlayBadgeSx = {
  borderRadius: 4,
  bgcolor: (theme: Theme) => theme.palette.overlay["modalChip"],
  color: "common.white",
  fontWeight: 600,
} as const;

/** Full-bleed `<Box component="img">` (or `"video"`) cover fit: fixed-size thumbnails (upload previews, taxon-tree swatches, detail-page photo strips) and the Live ID camera feed. */
export const coverImageSx = {
  width: "100%",
  height: "100%",
  objectFit: "cover",
  display: "block",
} as const;

/** Corner radius (theme spacing units, 10px) for phone batch cards, tiles and tree rows. */
export const cardRadius = 1.25;

/** Corner radius (theme spacing units, 12px) for phone panels, outlined paper and option rows. */
export const panelRadius = 1.5;

/** Rounded, clipped frame for photo thumbnails (upload previews, photo strips, batch cards). */
export const thumbnailFrameSx = { borderRadius: 1, overflow: "hidden" } as const;

/** Edge length (px) of the square cover thumbnail at the head of a batch row or card. */
export const rowThumbSize = 56;

/** Fixed-size, non-shrinking thumbnail frame at the head of a batch row (phone upload list, suggestion row). */
export const rowThumbSx = {
  width: rowThumbSize,
  height: rowThumbSize,
  flexShrink: 0,
  ...thumbnailFrameSx,
} as const;

/**
 * Frosted "glass" backdrop shared by sticky/translucent surfaces (the app's
 * `TopBar` and detail-page `stickyHeaderSx`): a blurred pane with a
 * bottom divider. Callers add their own `backgroundColor`/`bgcolor` (each
 * surface derives its translucency from a different palette source) and
 * positioning/`zIndex`.
 */
export const glassBlurSx = {
  backdropFilter: "blur(8px)",
  borderBottom: 1,
  borderColor: "divider",
} as const;

/**
 * Sticky, blurred "glass" header for detail pages: pins to the top of a
 * scrolling pane with a translucent backdrop derived from the page background,
 * so content scrolls under it. Mode-aware via the theme palette.
 */
export const stickyHeaderSx: SxProps<Theme> = {
  position: "sticky",
  top: 0,
  zIndex: 3,
  px: { xs: 2, sm: 4 },
  py: 1.25,
  ...glassBlurSx,
  display: "flex",
  alignItems: "center",
  backgroundColor: (theme) => alpha(theme.palette.background.default, 0.86),
};

/**
 * Left-accent row shell shared by feed-style lists (identification history,
 * comments): a colored border-left with rounded outer corners. Callers add
 * their own `borderColor` and hover behavior on top.
 */
export const accentListItemSx = {
  pl: 2,
  borderLeft: 3,
  // Square on the accent side; half the theme corner radius on the outer side.
  borderRadius: (theme: Theme) => {
    const r = Number(theme.shape.borderRadius) * 0.5;
    return `0 ${r}px ${r}px 0`;
  },
  py: 1,
} as const;

type Corner = "top-left" | "top-right" | "bottom-left" | "bottom-right";

const CORNER_EDGES: Record<Corner, { vertical: "top" | "bottom"; horizontal: "left" | "right" }> = {
  "top-left": { vertical: "top", horizontal: "left" },
  "top-right": { vertical: "top", horizontal: "right" },
  "bottom-left": { vertical: "bottom", horizontal: "left" },
  "bottom-right": { vertical: "bottom", horizontal: "right" },
};

/**
 * Offset for a control pinned to a card/surface/screen corner (badges, close
 * buttons, map controls, the FAB). `sx`'s built-in spacing transform covers
 * margin/padding/gap but not top/right/bottom/left, so a bare number there is
 * raw px, not the spacing scale — this keeps corner offsets on it instead.
 * `size` picks `theme.spacing()` for a tiny thumbnail control (`"xs"`), a
 * card/dialog/map control (`"sm"`, the default), or a full-bleed overlay
 * (`"lg"`); `position` defaults to `"absolute"` (pinned to a positioned
 * ancestor) and can be set to `"fixed"` for a viewport-pinned control.
 */
export const cornerPinSx =
  (
    corner: Corner,
    {
      size = "sm",
      position = "absolute",
    }: { size?: "xs" | "sm" | "lg"; position?: "absolute" | "fixed" } = {},
  ) =>
  (theme: Theme) => {
    const inset = theme.spacing(size === "xs" ? 0.25 : size === "lg" ? 2 : 1);
    const { vertical, horizontal } = CORNER_EDGES[corner];
    return { position, [vertical]: inset, [horizontal]: inset };
  };

/** Shared hover-transition timing for left-accent feed rows. */
export const accentListItemTransitionSx = {
  transition: "background-color 0.2s ease, border-left-color 0.2s ease",
} as const;

/**
 * Full-bleed absolute overlay for a `Skeleton` layered over an image's
 * `position: relative` container, shared by `ImageWithSkeleton` and its
 * static loading-state counterpart so the two can't drift apart.
 */
export const imageSkeletonOverlaySx = {
  position: "absolute",
  inset: 0,
  width: "100%",
  height: "100%",
} as const;

/** Primary CTA button in a `FullPageStatus` action row (NotFound, ErrorBoundary). */
export const fullPageStatusPrimaryActionSx = {
  px: 4,
  py: 1,
  fontWeight: 600,
} as const;

/** Secondary CTA button in a `FullPageStatus` action row (NotFound, ErrorBoundary). */
export const fullPageStatusSecondaryActionSx = {
  px: 3,
} as const;

/**
 * Dense text size for data-table/code cells (below `body2`'s default 0.875rem),
 * shared by `LexiconView`'s schema table and `ExploreTable` so the two don't
 * each hand-roll their own tuning of the same shrink.
 */
export const denseTableCellSx = { fontSize: "0.8rem" } as const;

/**
 * Paper styling for the header dropdown menus (TopBar account menu, CreateMenu):
 * inset, rounded items. Callers add their own `mt` since the two anchor differently.
 */
export const headerMenuPaperSx = {
  minWidth: 200,
  "& .MuiMenuItem-root": { px: 2, py: 1, borderRadius: 1, mx: 1, my: 0.5 },
} as const;

/** Minimum height for secondary touch controls on the batch screens (44px, Apple's HIG minimum). */
export const touchTarget = 44;

/** Minimum height for primary touch controls on the batch screens (48px, Material's touch target). */
export const touchTargetLarge = 48;

/** Minimum height for tall tappable rows and phone app bars (64px: two lines of text plus padding). */
export const tallRowMinHeight = 64;

/** Fixed header block above a phone batch screen's scrolling list: title, status line, filters. */
export const phoneHeaderSx = { flexShrink: 0, px: 2, pt: 2, pb: 1.5 } as const;
