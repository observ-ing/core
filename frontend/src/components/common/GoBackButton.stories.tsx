import type { Meta, StoryObj } from "@storybook/react-vite";
import { Button } from "@mui/material";
import SearchOffIcon from "@mui/icons-material/SearchOff";
import { FullPageStatus } from "./FullPageStatus";
import { GoBackButton } from "./GoBackButton";
import { fullPageStatusPrimaryActionSx } from "./layoutSx";

const meta = {
  title: "Common/GoBackButton",
  component: GoBackButton,
  parameters: {
    layout: "padded",
  },
  tags: ["autodocs"],
} satisfies Meta<typeof GoBackButton>;

export default meta;
type Story = StoryObj<typeof meta>;

export const Default: Story = {};

/** The only action on a `FullPageStatus`, as on the profile, taxon and observation pages. */
export const InFullPageStatus: Story = {
  render: (args) => (
    <FullPageStatus
      icon={<SearchOffIcon />}
      title="Taxon not found"
      description="It may have been removed, or the link you followed is incorrect."
      actions={<GoBackButton {...args} />}
    />
  ),
};

/** Neutral beside a primary action, as on the 404 page. */
export const BesidePrimaryAction: Story = {
  args: { color: "inherit" },
  render: (args) => (
    <FullPageStatus
      icon={<SearchOffIcon />}
      title="Page not found"
      description="The page you're looking for doesn't exist or has been moved."
      actions={
        <>
          <Button variant="contained" sx={fullPageStatusPrimaryActionSx}>
            Go home
          </Button>
          <GoBackButton {...args} />
        </>
      }
    />
  ),
};
