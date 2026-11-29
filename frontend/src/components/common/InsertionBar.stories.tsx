import type { Meta, StoryObj } from "@storybook/react-vite";
import { Box } from "@mui/material";
import { InsertionBar } from "./InsertionBar";

const tileSx = { width: 64, height: 64, borderRadius: 1, bgcolor: "action.selected" } as const;

const meta = {
  title: "Common/InsertionBar",
  component: InsertionBar,
  tags: ["autodocs"],
} satisfies Meta<typeof InsertionBar>;

export default meta;
type Story = StoryObj<typeof meta>;

/** Inline between two tiles in a flex row, as in a batch card's photo strip. */
export const Inline: Story = {
  render: (args) => (
    <Box sx={{ display: "flex", gap: 1, height: 64 }}>
      <Box sx={tileSx} />
      <InsertionBar {...args} />
      <Box sx={tileSx} />
    </Box>
  ),
};

/** Overlaid on a tile's left edge, as in the upload modal and phone photo grid. */
export const LeftEdge: Story = {
  args: { side: "left" },
  render: (args) => (
    <Box sx={{ display: "flex", gap: 1.5, p: 1 }}>
      <Box sx={tileSx} />
      <Box sx={{ ...tileSx, position: "relative" }}>
        <InsertionBar {...args} />
      </Box>
    </Box>
  ),
};

/** Overlaid on the last tile's right edge, for a drop at the end of the list. */
export const RightEdge: Story = {
  args: { side: "right" },
  render: (args) => (
    <Box sx={{ display: "flex", gap: 1.5, p: 1 }}>
      <Box sx={tileSx} />
      <Box sx={{ ...tileSx, position: "relative" }}>
        <InsertionBar {...args} />
      </Box>
    </Box>
  ),
};
