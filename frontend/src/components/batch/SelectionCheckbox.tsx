import { Box, Checkbox } from "@mui/material";
import CheckIcon from "@mui/icons-material/Check";
import { rowIconSx } from "../common/layoutSx";

interface SelectionBoxProps {
  checked: boolean;
  /** Worked by finger: drawn larger (28px rather than 24px). */
  touch?: boolean;
}

/**
 * The checkbox glyph drawn over a photo. MUI's default is an outline, or a
 * filled box with the tick cut out of it, so over a photo the tick is whatever
 * the photo is. This one is opaque: a white rim sets it off from any background
 * and the tick is drawn in a color of its own.
 *
 * Purely visual; use `SelectionCheckbox` for a control of its own.
 */
export function SelectionBox({ checked, touch = false }: SelectionBoxProps) {
  const size = touch ? 28 : 24;
  return (
    <Box
      sx={{
        width: size,
        height: size,
        display: "flex",
        alignItems: "center",
        justifyContent: "center",
        borderRadius: 0.75,
        border: 2,
        borderColor: "common.white",
        bgcolor: (theme) => (checked ? theme.palette.primary.main : theme.palette.overlay["chip"]),
        color: "primary.contrastText",
        boxShadow: (theme) => theme.palette.cardShadow["selectBox"],
      }}
    >
      {checked && <CheckIcon sx={rowIconSx} />}
    </Box>
  );
}

interface SelectionCheckboxProps extends SelectionBoxProps {
  onChange: () => void;
}

/**
 * Checkbox that selects an observation, pinned to the top-left corner of its
 * batch card's cover photo (the nearest positioned ancestor).
 */
export function SelectionCheckbox({ checked, touch = false, onChange }: SelectionCheckboxProps) {
  return (
    <Checkbox
      checked={checked}
      onChange={onChange}
      slotProps={{ input: { "aria-label": "Select observation" } }}
      icon={<SelectionBox checked={false} touch={touch} />}
      checkedIcon={<SelectionBox checked touch={touch} />}
      sx={{ position: "absolute", top: 0, left: 0 }}
    />
  );
}
