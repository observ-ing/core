import { useState } from "react";
import type { Meta, StoryObj } from "@storybook/react-vite";
import { DarkMode, LightMode, SettingsBrightness } from "@mui/icons-material";
import { expect, fn, userEvent, within } from "storybook/test";
import { SettingsToggleGroup } from "./SettingsToggleGroup";

const meta = {
  title: "Settings/SettingsToggleGroup",
  component: SettingsToggleGroup,
  tags: ["autodocs"],
  args: { onChange: fn() },
  render: function Render(args) {
    const [value, setValue] = useState(args.value);
    return (
      <SettingsToggleGroup
        {...args}
        value={value}
        onChange={(next) => {
          setValue(next);
          args.onChange(next);
        }}
      />
    );
  },
} satisfies Meta<typeof SettingsToggleGroup>;

export default meta;
type Story = StoryObj<typeof meta>;

export const TextOnly: Story = {
  args: {
    value: "common",
    label: "Taxon name order",
    options: [
      { value: "common", label: "Common name first" },
      { value: "scientific", label: "Scientific name first" },
    ],
  },
};

export const WithIcons: Story = {
  args: {
    value: "system",
    label: "Theme mode",
    options: [
      { value: "light", label: "Light", icon: <LightMode fontSize="small" /> },
      { value: "dark", label: "Dark", icon: <DarkMode fontSize="small" /> },
      { value: "system", label: "System", icon: <SettingsBrightness fontSize="small" /> },
    ],
  },
};

/** Clicking the selected option again leaves it selected and reports nothing. */
export const KeepsSelection: Story = {
  args: TextOnly.args,
  play: async ({ canvasElement, args }) => {
    const canvas = within(canvasElement);
    const common = canvas.getByRole("button", { name: "Common name first" });
    const scientific = canvas.getByRole("button", { name: "Scientific name first" });

    await userEvent.click(common);
    await expect(args.onChange).not.toHaveBeenCalled();
    await expect(common).toHaveAttribute("aria-pressed", "true");

    await userEvent.click(scientific);
    await expect(args.onChange).toHaveBeenCalledTimes(1);
    await expect(args.onChange).toHaveBeenCalledWith("scientific");
    await expect(scientific).toHaveAttribute("aria-pressed", "true");
  },
};
