import type { Meta, StoryObj } from "@storybook/react-vite";
import { expect, userEvent, within } from "storybook/test";
import { Typography } from "@mui/material";
import InfoOutlinedIcon from "@mui/icons-material/InfoOutlined";
import { CollapsibleSection } from "./CollapsibleSection";
import { sectionIconSx } from "./Section";
import { CountChip } from "./CountChip";

const meta = {
  title: "Common/CollapsibleSection",
  component: CollapsibleSection,
  parameters: {
    layout: "padded",
  },
  tags: ["autodocs"],
  args: {
    title: "Section title",
    children: <Typography variant="body2">Collapsible body content.</Typography>,
  },
} satisfies Meta<typeof CollapsibleSection>;

export default meta;
type Story = StoryObj<typeof meta>;

export const Collapsed: Story = {};

export const Expanded: Story = {
  args: { defaultExpanded: true },
};

export const WithIconAndCount: Story = {
  args: {
    defaultExpanded: true,
    icon: <InfoOutlinedIcon sx={sectionIconSx} />,
    trailing: <CountChip count={3} />,
  },
  // The header is the section's only button, its name includes the count, and
  // one Tab reaches it.
  play: async ({ canvasElement }) => {
    const header = within(canvasElement).getByRole("button", { name: "Section title 3" });
    await expect(header).toHaveAttribute("aria-expanded", "true");
    await userEvent.tab();
    await expect(header).toHaveFocus();
    await userEvent.keyboard("{Enter}");
    await expect(header).toHaveAttribute("aria-expanded", "false");
    await userEvent.keyboard("{Enter}");
    await expect(header).toHaveAttribute("aria-expanded", "true");
  },
};
