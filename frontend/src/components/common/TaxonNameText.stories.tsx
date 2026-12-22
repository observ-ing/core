import type { Meta, StoryObj } from "@storybook/react-vite";
import { Box } from "@mui/material";
import { TaxonNameText } from "./TaxonNameText";

const meta = {
  title: "Common/TaxonNameText",
  component: TaxonNameText,
  parameters: {
    layout: "centered",
  },
  tags: ["autodocs"],
  args: {
    name: { text: "Quercus robur", scientific: true },
    rank: "species",
  },
} satisfies Meta<typeof TaxonNameText>;

export default meta;
type Story = StoryObj<typeof meta>;

export const ScientificName: Story = {};

export const CommonNameUpright: Story = {
  args: {
    name: { text: "English Oak", scientific: false },
  },
};

export const FamilyNotItalicized: Story = {
  args: {
    name: { text: "Fagaceae", scientific: true },
    rank: "family",
  },
};

/** The two-line pairing used by search results and the taxon tree. */
export const PrimaryAndSecondary: Story = {
  render: (args) => (
    <Box>
      <TaxonNameText
        name={{ text: "English Oak", scientific: false }}
        rank="species"
        sx={{ fontWeight: 600 }}
      />
      <TaxonNameText {...args} variant="caption" component="div" sx={{ color: "text.secondary" }} />
    </Box>
  ),
};

export const Truncated: Story = {
  args: {
    name: { text: "Strongylocentrotus droebachiensis", scientific: true },
    noWrap: true,
  },
  decorators: [
    (Story) => (
      <Box sx={{ width: 160 }}>
        <Story />
      </Box>
    ),
  ],
};
