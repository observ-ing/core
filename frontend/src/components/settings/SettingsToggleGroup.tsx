import type { ReactNode } from "react";
import { ToggleButton, ToggleButtonGroup } from "@mui/material";

interface SettingsToggleOption<T extends string> {
  value: T;
  label: string;
  icon?: ReactNode;
  /** Accessible name, when the visible label is too terse on its own. */
  ariaLabel?: string;
}

interface SettingsToggleGroupProps<T extends string> {
  value: T;
  /** Called only with a new choice: clicking the selected option keeps it selected. */
  onChange: (value: T) => void;
  /** Accessible name for the group. */
  label: string;
  options: readonly SettingsToggleOption<T>[];
}

/** Pick-exactly-one toggle row shared by the settings page sections. */
export function SettingsToggleGroup<T extends string>({
  value,
  onChange,
  label,
  options,
}: SettingsToggleGroupProps<T>) {
  return (
    <ToggleButtonGroup
      value={value}
      exclusive
      onChange={(_, next: T | null) => {
        // MUI reports null when the selected button is clicked again.
        if (next !== null) onChange(next);
      }}
      aria-label={label}
    >
      {options.map((option) => (
        <ToggleButton
          key={option.value}
          value={option.value}
          aria-label={option.ariaLabel}
          sx={{ px: 3, py: 1, gap: 1 }}
        >
          {option.icon}
          {option.label}
        </ToggleButton>
      ))}
    </ToggleButtonGroup>
  );
}
