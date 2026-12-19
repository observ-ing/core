import { finePrintFontSize } from "./layoutSx";

/** Compact count badge — numeric labels in section headers and filter pills. */
export const countChipSx = { height: 20, fontSize: "0.75rem" };

/** Compact label badge — type/category text labels at xs size (e.g. in data tables). */
export const labelChipSx = { height: 20, fontSize: finePrintFontSize };

/** Tiny value badge — enumerated values listed inline, smaller than labelChipSx. */
export const valueChipSx = { height: 18, fontSize: "0.6rem" };
