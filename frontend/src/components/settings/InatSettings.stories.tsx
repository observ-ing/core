import type { Meta, StoryObj } from "@storybook/react-vite";
import { http, HttpResponse } from "msw";
import { InatSettings } from "./InatSettings";
import { ALICE_USER } from "../../../.storybook/fixtures";
import type { InatAccountResponse } from "../../bindings/InatAccountResponse";
import type { UserPreferencesResponse } from "../../bindings/UserPreferencesResponse";

// The section asks the server about the signed-in user's linked account and
// preferences, so every story needs a user and both responses.
const signedIn = {
  storeOptions: { preloadedState: { auth: { user: ALICE_USER, isLoading: false } } },
};

const UNSET: UserPreferencesResponse = {
  defaultLicense: null,
  basemap: null,
  crosspostInaturalist: null,
  crosspostInaturalistRequirePhotos: null,
  scientificNameFirst: null,
};

const account = (body: InatAccountResponse, prefs: UserPreferencesResponse = UNSET) => ({
  handlers: [
    http.get("/api/inat/account", () => HttpResponse.json(body)),
    http.get("/api/user/preferences", () => HttpResponse.json(prefs)),
  ],
});

const meta = {
  title: "Settings/InatSettings",
  component: InatSettings,
  tags: ["autodocs"],
} satisfies Meta<typeof InatSettings>;

export default meta;
type Story = StoryObj<typeof meta>;

export const NotConnected: Story = {
  parameters: {
    ...signedIn,
    msw: account({ enabled: true, login: null, linkedAt: null }),
  },
};

export const Connected: Story = {
  parameters: {
    ...signedIn,
    msw: account({ enabled: true, login: "alice", linkedAt: "2026-10-07T00:00:00Z" }),
  },
};

export const ConnectedPostingNewObservations: Story = {
  parameters: {
    ...signedIn,
    msw: account(
      { enabled: true, login: "alice", linkedAt: "2026-10-07T00:00:00Z" },
      { ...UNSET, crosspostInaturalist: true },
    ),
  },
};

// Renders nothing: the server has no iNaturalist application configured.
export const TurnedOff: Story = {
  parameters: {
    ...signedIn,
    msw: account({ enabled: false, login: null, linkedAt: null }),
  },
};
