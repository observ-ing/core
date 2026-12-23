import type { Meta, StoryObj } from "@storybook/react-vite";
import { Box } from "@mui/material";
import { coverImageSx } from "../common/layoutSx";
import { PhotoBusyOverlay } from "./PhotoBusyOverlay";
import { storyPhoto } from "./storyFixtures";

const meta = {
  title: "Batch/PhotoBusyOverlay",
  component: PhotoBusyOverlay,
  tags: ["autodocs"],
  decorators: [
    (Story) => (
      <Box sx={{ position: "relative", width: 240, aspectRatio: "4 / 3" }}>
        <Box component="img" src={storyPhoto(0).previewUrl} alt="" sx={coverImageSx} />
        <Story />
      </Box>
    ),
  ],
} satisfies Meta<typeof PhotoBusyOverlay>;

export default meta;
type Story = StoryObj<typeof meta>;

/** Over a desktop batch card's cover photo while it is read or uploaded. */
export const Default: Story = {};

/** Smaller spinner for the phone grid's two-column tiles. */
export const PhoneTile: Story = {
  args: { size: 28 },
};
