import type { Meta, StoryObj } from "@storybook/react-vite";
import { Box, Typography, Button, Stack } from "@mui/material";
import { expect, screen } from "storybook/test";
import { ModalOverlay } from "./ModalOverlay";

const meta = {
  title: "Modals/ModalOverlay",
  component: ModalOverlay,
  parameters: {
    layout: "fullscreen",
  },
  tags: ["autodocs"],
  args: {
    onClose: () => undefined,
    title: "Modal title",
  },
} satisfies Meta<typeof ModalOverlay>;

export default meta;
type Story = StoryObj<typeof meta>;

const sampleContent = (
  <Stack spacing={2}>
    <Typography variant="body2">
      This is a generic modal overlay you can drop arbitrary content into.
    </Typography>
    <Box>
      <Button variant="contained">Confirm</Button>
    </Box>
  </Stack>
);

export const Closed: Story = {
  args: {
    open: false,
    children: sampleContent,
  },
};

export const Open: Story = {
  args: {
    open: true,
    children: sampleContent,
  },
  // The title names the dialog, so a screen reader announces which one opened.
  play: async () => {
    await expect(await screen.findByRole("dialog", { name: "Modal title" })).toBeInTheDocument();
  },
};

export const WithDescription: Story = {
  args: {
    open: true,
    description: "A line or two on what this modal is for, under its title.",
    children: sampleContent,
  },
};

export const WideModal: Story = {
  args: {
    open: true,
    maxWidth: "md",
    children: sampleContent,
  },
};
