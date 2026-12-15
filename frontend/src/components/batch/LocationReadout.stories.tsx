import type { Meta, StoryObj } from "@storybook/react-vite";
import { Box } from "@mui/material";
import { LocationReadout } from "./LocationReadout";

const meta = {
  title: "Batch/LocationReadout",
  component: LocationReadout,
  tags: ["autodocs"],
  args: { label: "New location", latitude: 37.774929, longitude: -122.419416 },
  decorators: [
    (Story) => (
      <Box sx={{ width: 360 }}>
        <Story />
      </Box>
    ),
  ],
} satisfies Meta<typeof LocationReadout>;

export default meta;
type Story = StoryObj<typeof meta>;

/** A point picked for several observations at once. */
export const NewLocation: Story = {};

/** A single observation that already had a location, on the phone location step. */
export const ExistingLocation: Story = {
  args: { label: "Location" },
};

/** Southern/eastern hemisphere coordinates with negative latitude. */
export const SouthernHemisphere: Story = {
  args: { latitude: -33.86882, longitude: 151.20929 },
};

/** Narrow container: the label and coordinates stay on one row with a gap. */
export const Narrow: Story = {
  decorators: [
    (Story) => (
      <Box sx={{ width: 240 }}>
        <Story />
      </Box>
    ),
  ],
};
