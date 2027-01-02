import type { Meta, StoryObj } from "@storybook/react-vite";
import { ExpandChevron } from "./ExpandChevron";

const meta = {
  title: "Common/ExpandChevron",
  component: ExpandChevron,
  tags: ["autodocs"],
} satisfies Meta<typeof ExpandChevron>;

export default meta;
type Story = StoryObj<typeof meta>;

export const Collapsed: Story = {
  args: { expanded: false },
};

export const Expanded: Story = {
  args: { expanded: true },
};
