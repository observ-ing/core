import { createSlice, createAsyncThunk } from "@reduxjs/toolkit";
import type { User } from "../services/types";
import * as api from "../services/api";
import { clearQueryCache } from "../lib/query/queryClient";
import { clearPendingTombstones } from "../lib/query/occurrenceCache";

// Auth holds only the session (the viewer gate). User preferences are server
// state and live in the TanStack Query cache (lib/query `useUserPreferences` /
// `useUpdatePreferences`).
interface AuthState {
  user: User | null;
  isLoading: boolean;
  /** Checks in a row that couldn't reach the server; `useAuthCheck` retries while there are any. */
  failedChecks: number;
}

const initialState: AuthState = {
  user: null,
  isLoading: true,
  failedChecks: 0,
};

export const checkAuth = createAsyncThunk("auth/checkAuth", async () => {
  return api.checkAuth();
});

export const logout = createAsyncThunk("auth/logout", async () => {
  await api.logout();
  // Drop all cached per-user server state so the next viewer on this device
  // can't see the previous one's likes/feeds/notifications/preferences.
  clearQueryCache();
  clearPendingTombstones();
});

const authSlice = createSlice({
  name: "auth",
  initialState,
  reducers: {},
  extraReducers: (builder) => {
    builder
      // No pending case: `isLoading` starts true for the first check, and later
      // ones run in the background without hiding what's on screen.
      .addCase(checkAuth.fulfilled, (state, action) => {
        state.user = action.payload;
        state.isLoading = false;
        state.failedChecks = 0;
      })
      // The server couldn't be asked, so whoever was signed in still is.
      // `useAuthCheck` asks again.
      .addCase(checkAuth.rejected, (state) => {
        state.isLoading = false;
        state.failedChecks += 1;
      })
      .addCase(logout.fulfilled, (state) => {
        state.user = null;
      });
  },
});

export default authSlice.reducer;
