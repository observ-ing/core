import { createSlice, type PayloadAction } from "@reduxjs/toolkit";
import type { PaletteMode } from "@mui/material";
import type { Occurrence } from "../services/types";

const THEME_STORAGE_KEY = "observing-theme-mode";

type ThemeMode = PaletteMode | "system";

function getSystemTheme(): PaletteMode {
  if (typeof window === "undefined") return "dark";
  return window.matchMedia("(prefers-color-scheme: dark)").matches ? "dark" : "light";
}

function getStoredTheme(): ThemeMode {
  if (typeof window === "undefined") return "system";
  const stored = localStorage.getItem(THEME_STORAGE_KEY);
  if (stored === "dark" || stored === "light" || stored === "system") {
    return stored;
  }
  return "system";
}

function getEffectiveTheme(mode: ThemeMode): PaletteMode {
  return mode === "system" ? getSystemTheme() : mode;
}

interface Toast {
  id: string;
  message: string;
  type: "success" | "error";
}

interface UIState {
  loginModalOpen: boolean;
  uploadModalOpen: boolean;
  editingObservation: Occurrence | null;
  // One of the user's own observations that the upload modal is drafting a
  // duplicate of: a new observation sharing its photos, time and place.
  duplicatingObservation: Occurrence | null;
  deleteConfirmObservation: Occurrence | null;
  // AT URI of an observation whose delete is in progress / just completed. The
  // detail query is disabled for it so it doesn't refetch the now-removed row
  // (a 404) in the gap before the detail page navigates away.
  deletingObservationUri: string | null;
  toasts: Toast[];
  currentLocation: { lat: number; lng: number } | null;
  themeMode: ThemeMode;
  effectiveTheme: PaletteMode;
}

const storedTheme = getStoredTheme();

const initialState: UIState = {
  loginModalOpen: false,
  uploadModalOpen: false,
  editingObservation: null,
  duplicatingObservation: null,
  deleteConfirmObservation: null,
  deletingObservationUri: null,
  toasts: [],
  currentLocation: null,
  themeMode: storedTheme,
  effectiveTheme: getEffectiveTheme(storedTheme),
};

const uiSlice = createSlice({
  name: "ui",
  initialState,
  reducers: {
    openLoginModal: (state) => {
      state.loginModalOpen = true;
    },
    closeLoginModal: (state) => {
      state.loginModalOpen = false;
    },
    openUploadModal: (state) => {
      state.uploadModalOpen = true;
      state.editingObservation = null;
      state.duplicatingObservation = null;
    },
    openEditModal: (state, action: PayloadAction<Occurrence>) => {
      state.uploadModalOpen = true;
      state.editingObservation = action.payload;
      state.duplicatingObservation = null;
    },
    openDuplicateModal: (state, action: PayloadAction<Occurrence>) => {
      state.uploadModalOpen = true;
      state.editingObservation = null;
      state.duplicatingObservation = action.payload;
    },
    closeUploadModal: (state) => {
      state.uploadModalOpen = false;
      state.editingObservation = null;
      state.duplicatingObservation = null;
    },
    openDeleteConfirm: (state, action: PayloadAction<Occurrence>) => {
      state.deleteConfirmObservation = action.payload;
    },
    closeDeleteConfirm: (state) => {
      state.deleteConfirmObservation = null;
    },
    startDeletingObservation: (state, action: PayloadAction<string>) => {
      state.deletingObservationUri = action.payload;
    },
    clearDeletingObservation: (state) => {
      state.deletingObservationUri = null;
    },
    addToast: (state, action: PayloadAction<{ message: string; type: "success" | "error" }>) => {
      state.toasts.push({
        // randomUUID, not Date.now(): two toasts dispatched in the same tick
        // would collide, and removeToast filters by id — removing both.
        id: crypto.randomUUID(),
        ...action.payload,
      });
    },
    removeToast: (state, action: PayloadAction<string>) => {
      state.toasts = state.toasts.filter((t) => t.id !== action.payload);
    },
    setCurrentLocation: (state, action: PayloadAction<{ lat: number; lng: number } | null>) => {
      state.currentLocation = action.payload;
    },
    setThemeMode: (state, action: PayloadAction<ThemeMode>) => {
      state.themeMode = action.payload;
      state.effectiveTheme = getEffectiveTheme(action.payload);
      localStorage.setItem(THEME_STORAGE_KEY, action.payload);
    },
    updateSystemTheme: (state) => {
      if (state.themeMode === "system") {
        state.effectiveTheme = getSystemTheme();
      }
    },
  },
});

export const {
  openLoginModal,
  closeLoginModal,
  openUploadModal,
  openEditModal,
  openDuplicateModal,
  closeUploadModal,
  openDeleteConfirm,
  closeDeleteConfirm,
  startDeletingObservation,
  clearDeletingObservation,
  addToast,
  removeToast,
  setCurrentLocation,
  setThemeMode,
  updateSystemTheme,
} = uiSlice.actions;

export type { ThemeMode };

export default uiSlice.reducer;

// Non-Redux bridge for passing File objects to the upload modal.
// File objects are non-serializable and cannot be stored in Redux state.
let _pendingFiles: File[] = [];
export function setPendingUploadFiles(files: File[]) {
  _pendingFiles = files;
}
export function consumePendingUploadFiles(): File[] {
  const files = _pendingFiles;
  _pendingFiles = [];
  return files;
}
