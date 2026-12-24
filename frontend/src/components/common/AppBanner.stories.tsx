import type { Meta, StoryObj } from "@storybook/react-vite";
import { AppBanner } from "./AppBanner";

const meta = {
  title: "Common/AppBanner",
  component: AppBanner,
  parameters: {
    layout: "fullscreen",
  },
  tags: ["autodocs"],
} satisfies Meta<typeof AppBanner>;

export default meta;
type Story = StoryObj<typeof meta>;

/** The pre-release notice under the app's top bar. */
export const Warning: Story = {
  args: {
    severity: "warning",
    children: (
      <>
        <strong>Pre-release:</strong> This is an early alpha. The database may be wiped at any time
        without notice.
      </>
    ),
  },
};

/** The severity `OfflineBanner` uses. */
export const Info: Story = {
  args: {
    severity: "info",
    children: "You're offline. Some content may be unavailable until you reconnect.",
  },
};
