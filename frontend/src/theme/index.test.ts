import { describe, expect, it } from "vitest";
import { getContrastRatio } from "@mui/material/styles";
import { darkTheme, lightTheme } from "./index";

// `text.disabled` doubles as the tertiary text color (timestamps, captions,
// empty states), so every text token has to stay readable, not just the first two.
const WCAG_AA = 4.5;

describe.each([
  ["light", lightTheme],
  ["dark", darkTheme],
])("%s theme text contrast", (_mode, { palette }) => {
  const surfaces = {
    "background.default": palette.background.default,
    "background.paper": palette.background.paper,
    placeholder: palette.placeholder,
  };

  for (const token of ["primary", "secondary", "disabled"] as const) {
    it.each(Object.entries(surfaces))(`text.${token} meets AA on %s`, (_surface, background) => {
      expect(getContrastRatio(palette.text[token], background)).toBeGreaterThanOrEqual(WCAG_AA);
    });
  }

  // Outlined info chips use `info.main` as their label color.
  it.each(Object.entries(surfaces))("info.main meets AA on %s", (_surface, background) => {
    expect(getContrastRatio(palette.info.main, background)).toBeGreaterThanOrEqual(WCAG_AA);
  });
});
