import type { Meta, StoryObj } from "@storybook/react-vite";
import { Box } from "@mui/material";
import { coverImageSx } from "../common/layoutSx";
import { SelectionCheckbox } from "./SelectionCheckbox";
import { storyPhoto } from "./storyFixtures";

const meta = {
  title: "Batch/SelectionCheckbox",
  component: SelectionCheckbox,
  tags: ["autodocs"],
  args: { checked: false, onChange: () => undefined },
  decorators: [
    (Story) => (
      <Box sx={{ position: "relative", width: 240, aspectRatio: "4 / 3" }}>
        <Box component="img" src={storyPhoto(0).previewUrl} alt="" sx={coverImageSx} />
        <Story />
      </Box>
    ),
  ],
} satisfies Meta<typeof SelectionCheckbox>;

export default meta;
type Story = StoryObj<typeof meta>;

/** Over a desktop batch card's cover photo. */
export const Unchecked: Story = {};

export const Checked: Story = {
  args: { checked: true },
};

/** Larger glyph for cards worked by finger, as in the phone grid. */
export const TouchUnchecked: Story = {
  args: { touch: true },
};

export const TouchChecked: Story = {
  args: { checked: true, touch: true },
};
