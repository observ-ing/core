import type { Meta, StoryObj } from "@storybook/react-vite";
import { Button, Typography } from "@mui/material";
import CheckIcon from "@mui/icons-material/Check";
import EditIcon from "@mui/icons-material/Edit";
import CallMergeIcon from "@mui/icons-material/CallMerge";
import CallSplitIcon from "@mui/icons-material/CallSplit";
import DeleteOutlineIcon from "@mui/icons-material/DeleteOutlined";
import { PhoneStep, StackedAction, StackedActions } from "./PhoneStep";
import { phoneFrame } from "./phoneStoryFixtures";

const meta = {
  title: "Batch/Phone/PhoneStep",
  component: PhoneStep,
  parameters: { layout: "centered" },
  tags: ["autodocs"],
  decorators: [phoneFrame],
  args: {
    title: "Remarks",
    backLabel: "Back to observation",
    onBack: () => {},
    children: <Typography>The step's own content scrolls here.</Typography>,
  },
} satisfies Meta<typeof PhoneStep>;

export default meta;
type Story = StoryObj<typeof meta>;

export const Plain: Story = {};

export const WithWarningAndFooter: Story = {
  args: {
    title: "Observation 5 of 12",
    subtitle: "Missing location",
    subtitleWarns: true,
    footer: (
      <Button variant="contained" startIcon={<CheckIcon />}>
        Done
      </Button>
    ),
  },
};

/** A footer of four icon-over-label actions, as the grid and photo screens use in selection mode. */
export const WithStackedActions: Story = {
  args: {
    title: "2 selected",
    footer: (
      <StackedActions>
        <StackedAction startIcon={<EditIcon />}>Edit</StackedAction>
        <StackedAction startIcon={<CallMergeIcon />} color="primary" variant="contained">
          Combine
        </StackedAction>
        <StackedAction startIcon={<CallSplitIcon />} disabled>
          Split photos
        </StackedAction>
        <StackedAction startIcon={<DeleteOutlineIcon />} color="error">
          Remove
        </StackedAction>
      </StackedActions>
    ),
  },
};
