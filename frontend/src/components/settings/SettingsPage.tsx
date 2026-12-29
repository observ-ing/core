import { Typography } from "@mui/material";
import { LightMode, DarkMode, SettingsBrightness } from "@mui/icons-material";
import { usePageTitle } from "../../hooks/usePageTitle";
import { useToast } from "../../hooks/useToast";
import { useAppDispatch, useAppSelector } from "../../store";
import { setThemeMode } from "../../store/uiSlice";
import { useUserPreferences } from "../../lib/query/hooks";
import { useUpdatePreferences } from "../../lib/query/mutations";
import { useTaxonNameOrder } from "../../lib/taxonNames";
import { PageContainer } from "../common/PageContainer";
import { pageTitleSx } from "../common/layoutSx";
import { LicenseSelect } from "../common/LicenseSelect";
import { SettingsSection } from "./SettingsSection";
import { SettingsToggleGroup } from "./SettingsToggleGroup";
import { InatSettings } from "./InatSettings";

const NO_DEFAULT = "__none__";

export function SettingsPage() {
  usePageTitle("Settings");
  const dispatch = useAppDispatch();
  const toast = useToast();
  const themeMode = useAppSelector((state) => state.ui.themeMode);
  const user = useAppSelector((state) => state.auth.user);
  const { data: prefs } = useUserPreferences();
  const defaultLicense = prefs?.defaultLicense ?? null;
  const updatePrefs = useUpdatePreferences();
  const { scientificNameFirst, setScientificNameFirst } = useTaxonNameOrder();

  const handleLicenseChange = (raw: string) => {
    const next = raw === NO_DEFAULT ? null : raw;
    // The hook applies the change optimistically and rolls back on error.
    updatePrefs.mutate(
      { defaultLicense: next },
      {
        onError: (err) =>
          toast.error(err instanceof Error ? err.message : "Failed to save preference"),
      },
    );
  };

  return (
    <PageContainer maxWidth="sm">
      <Typography
        variant="h5"
        sx={{
          ...pageTitleSx,
          mb: 3,
        }}
      >
        Settings
      </Typography>

      <SettingsSection
        title="Appearance"
        description="Choose how Observ.ing looks to you. Select a single theme, or sync with your system settings."
        sx={{ mb: 3 }}
      >
        <SettingsToggleGroup
          value={themeMode}
          onChange={(mode) => dispatch(setThemeMode(mode))}
          label="Theme mode"
          options={[
            {
              value: "light",
              label: "Light",
              ariaLabel: "Light mode",
              icon: <LightMode fontSize="small" />,
            },
            {
              value: "dark",
              label: "Dark",
              ariaLabel: "Dark mode",
              icon: <DarkMode fontSize="small" />,
            },
            {
              value: "system",
              label: "System",
              ariaLabel: "System theme",
              icon: <SettingsBrightness fontSize="small" />,
            },
          ]}
        />
      </SettingsSection>

      <SettingsSection
        title="Taxon names"
        description="Choose which name comes first wherever a taxon's common and scientific names are shown together. Taxa without a common name always show the scientific name."
        sx={{ mb: 3 }}
      >
        <SettingsToggleGroup
          value={scientificNameFirst ? "scientific" : "common"}
          onChange={(order) => setScientificNameFirst(order === "scientific")}
          label="Taxon name order"
          options={[
            { value: "common", label: "Common name first" },
            { value: "scientific", label: "Scientific name first" },
          ]}
        />
      </SettingsSection>

      {user && (
        <SettingsSection
          title="Upload defaults"
          description="Pre-fill the license for new observation photos. You can still change it on each upload."
        >
          <LicenseSelect
            value={defaultLicense ?? NO_DEFAULT}
            onChange={handleLicenseChange}
            label="Default license"
            idPrefix="default-license"
            size="small"
            margin="none"
            disabled={updatePrefs.isPending}
            emptyOption={{ value: NO_DEFAULT, label: "No default (use CC BY)" }}
          />
        </SettingsSection>
      )}

      {user && <InatSettings />}
    </PageContainer>
  );
}
