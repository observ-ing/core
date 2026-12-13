import type { Meta, StoryObj } from "@storybook/react-vite";
import { UploadModal } from "./UploadModal";
import { ALICE_USER, FERN_OBSERVATION, OAK_OBSERVATION } from "../../../.storybook/fixtures";
import { lowPdsUploadLimitHandler } from "../../../.storybook/handlers";

const meta = {
  title: "Modals/UploadModal",
  component: UploadModal,
  parameters: {
    layout: "fullscreen",
  },
  tags: ["autodocs"],
} satisfies Meta<typeof UploadModal>;

export default meta;
type Story = StoryObj<typeof meta>;

const baseUiState = {
  loginModalOpen: false,
  uploadModalOpen: false,
  editingObservation: null,
  duplicatingObservation: null,
  deleteConfirmObservation: null,
  toasts: [],
  currentLocation: null,
  themeMode: "dark" as const,
  effectiveTheme: "dark" as const,
};

const signedInState = {
  auth: { user: ALICE_USER, isLoading: false },
};

export const Closed: Story = {
  parameters: {
    storeOptions: { preloadedState: signedInState },
  },
};

export const NewObservation: Story = {
  parameters: {
    storeOptions: {
      preloadedState: {
        ...signedInState,
        ui: { ...baseUiState, uploadModalOpen: true },
      },
    },
  },
};

/**
 * A viewer whose PDS accepts smaller photos than the lexicon allows: the
 * caption states the PDS's limit, and photos over it are refused when picked.
 */
export const NewObservationOnLowLimitPds: Story = {
  parameters: {
    storeOptions: {
      preloadedState: {
        ...signedInState,
        ui: { ...baseUiState, uploadModalOpen: true },
      },
    },
    msw: { handlers: [lowPdsUploadLimitHandler] },
  },
};

export const EditExisting: Story = {
  parameters: {
    storeOptions: {
      preloadedState: {
        ...signedInState,
        ui: {
          ...baseUiState,
          uploadModalOpen: true,
          editingObservation: OAK_OBSERVATION,
        },
      },
    },
  },
};

/**
 * Editing an observation that already cross-links to other platforms: the
 * "Also recorded on" field starts populated, because the save replaces the
 * record's whole list and would otherwise drop the entries.
 */
export const EditWithExternalRecords: Story = {
  parameters: {
    storeOptions: {
      preloadedState: {
        ...signedInState,
        ui: {
          ...baseUiState,
          uploadModalOpen: true,
          editingObservation: FERN_OBSERVATION,
        },
      },
    },
  },
};

/**
 * Editing an observation with the observer's own notes: the field starts
 * populated, because an edit that omits a remark deletes it. Event remarks
 * have no input but are carried through on save for the same reason.
 */
export const EditWithRemarks: Story = {
  parameters: {
    storeOptions: {
      preloadedState: {
        ...signedInState,
        ui: {
          ...baseUiState,
          uploadModalOpen: true,
          editingObservation: {
            ...OAK_OBSERVATION,
            occurrenceRemarks: "Mature tree, roughly 20 m tall. Acorns present.",
            eventRemarks: "Overcast after morning rain, on the north-facing slope.",
          },
        },
      },
    },
  },
};

/**
 * Duplicating one of the user's own observations, for another organism in
 * its photos: the photos, date and place start filled in from it, and the
 * taxon, count and notes start blank. Submitting shares the photos rather
 * than uploading copies.
 */
export const DuplicateExisting: Story = {
  parameters: {
    storeOptions: {
      preloadedState: {
        ...signedInState,
        ui: {
          ...baseUiState,
          uploadModalOpen: true,
          duplicatingObservation: OAK_OBSERVATION,
        },
      },
    },
  },
};

export const WithGeolocation: Story = {
  parameters: {
    storeOptions: {
      preloadedState: {
        ...signedInState,
        ui: {
          ...baseUiState,
          uploadModalOpen: true,
          currentLocation: { lat: 51.5074, lng: -0.1278 },
        },
      },
    },
  },
};
