import { createSlice, createAsyncThunk } from "@reduxjs/toolkit";
import { useSelector } from "react-redux";
import type { RootState, AppDispatch } from "./index";
import { fetchObservation, pollObservation } from "../services/api";
import type { OccurrenceDetailResponse } from "../services/types";
import { parseAtUri } from "../lib/utils";
import { forgetTombstone, reconcileOccurrence } from "../lib/query/occurrenceCache";
import { addToast } from "./uiSlice";

const STORAGE_KEY = "observing-pending-submissions";
// Resumed entries older than this are dropped: the ingester has almost
// certainly processed (or backfilled) the record by then, so there's nothing
// useful left to poll for — only a stale spinner.
const MAX_AGE_MS = 2 * 60 * 1000;

interface PendingSubmission {
  uri: string;
  cid: string;
  kind: "create" | "update";
  createdAt: number;
  /**
   * The name the submitter identified it as. The appview writes that
   * identification as its own record after the occurrence, so the ingester
   * can land the occurrence first; the poll waits for both.
   */
  scientificName?: string;
  /** Skip the per-submission toast; the batch uploader reports once for all. */
  quiet?: boolean;
}

interface PendingState {
  submissions: PendingSubmission[];
}

const initialState: PendingState = {
  submissions: [],
};

function loadPersisted(): PendingSubmission[] {
  if (typeof window === "undefined") return [];
  try {
    const raw = localStorage.getItem(STORAGE_KEY);
    if (!raw) return [];
    const parsed = JSON.parse(raw);
    if (!Array.isArray(parsed)) return [];
    const now = Date.now();
    return parsed.filter(
      (s): s is PendingSubmission =>
        s &&
        typeof s.uri === "string" &&
        typeof s.cid === "string" &&
        (s.kind === "create" || s.kind === "update") &&
        typeof s.createdAt === "number" &&
        (s.scientificName === undefined || typeof s.scientificName === "string") &&
        now - s.createdAt < MAX_AGE_MS,
    );
  } catch {
    return [];
  }
}

function persist(submissions: PendingSubmission[]) {
  if (typeof window === "undefined") return;
  try {
    if (submissions.length === 0) localStorage.removeItem(STORAGE_KEY);
    else localStorage.setItem(STORAGE_KEY, JSON.stringify(submissions));
  } catch {
    // Best-effort: a full or blocked localStorage must never break a submission.
  }
}

/**
 * Whether the ingester has caught up with a submission: the occurrence at the
 * written cid and, when the submitter named a taxon, their identification of
 * it. Swapping the tombstone in before the identification lands would show
 * the row as "Unidentified" until the next refresh.
 */
export function isSubmissionIngested(
  result: OccurrenceDetailResponse | null,
  { uri, cid, scientificName }: { uri: string; cid: string; scientificName?: string | undefined },
): boolean {
  if (result?.occurrence?.cid !== cid) return false;
  if (!scientificName) return true;
  const author = parseAtUri(uri)?.did;
  return result.identifications.some(
    (id) => id.did === author && id.scientific_name === scientificName,
  );
}

// Poll the ingester for a freshly written observation in the background, then
// notify on completion. The upload modal closes as soon as the PDS write
// returns; a client-built tombstone row (added by the modal on success) stands
// in for the record in the feeds until this poll confirms ingestion.
//
// Once the ingester has the canonical record we fetch it and `reconcileOccurrence`
// swaps it in for the tombstone in-place — no full feed refetch, so the feed's
// no-reorder behavior is preserved. On ingester timeout we leave the optimistic
// row as-is; it reconciles on the next natural refresh.
//
// pollObservation never throws (network errors resolve to a missed predicate),
// so this thunk fulfils even on ingester timeout — `processed` just reports
// whether the row (and its identification) showed up in time. If only the
// occurrence made it — say the identification write failed — that still
// replaces the tombstone, since the server's row is then the truth.
// `createdAt` is optional so resumed submissions can preserve their original
// timestamp (and keep aging out).
export const trackSubmission = createAsyncThunk<
  void,
  {
    uri: string;
    cid: string;
    kind: "create" | "update";
    createdAt?: number;
    scientificName?: string | undefined;
    quiet?: boolean;
  },
  { state: RootState; dispatch: AppDispatch }
>("pending/trackSubmission", async ({ uri, cid, kind, scientificName, quiet }, { dispatch }) => {
  const processed = await pollObservation(uri, (r) =>
    isSubmissionIngested(r, { uri, cid, scientificName }),
  );

  // Replace the tombstone (or a pre-edit row) with the canonical record now that
  // the ingester has the matching cid. Both create and update benefit: the
  // freshly-resolved taxonomy and real blob URLs land without a feed refetch.
  const detail = await fetchObservation(uri);
  if (detail?.occurrence?.cid === cid) reconcileOccurrence(detail);
  // Timed out: leave the row as it is, but let the next fetch show the server's.
  else forgetTombstone(uri);

  if (quiet) return;

  if (kind === "update") {
    dispatch(addToast({ message: "Observation updated successfully!", type: "success" }));
  } else {
    dispatch(
      addToast({
        message: processed
          ? "Observation submitted successfully!"
          : "Observation submitted! It may take a moment to appear.",
        type: "success",
      }),
    );
  }
});

// Re-arm any submissions that were still pending when the page was last
// unloaded. Each resumes the same poll against its stable uri/cid, so the
// indicator reappears and the lists still refresh once the ingester catches up.
export const resumePendingSubmissions = createAsyncThunk<
  void,
  void,
  { state: RootState; dispatch: AppDispatch }
>("pending/resume", async (_, { dispatch }) => {
  const entries = loadPersisted();
  // `loadPersisted` drops entries past MAX_AGE_MS but returns a filtered copy;
  // write it back so the expired ones actually leave storage. An all-stale key
  // dispatches nothing, so without this nothing would ever call `persist()` and
  // the dead key would outlive every reload.
  persist(entries);
  for (const entry of entries) {
    void dispatch(trackSubmission(entry));
  }
});

// In-flight submissions are keyed by their stable atproto `uri`, so the
// pending / settled lifecycle of trackSubmission is the single source of truth
// for both the indicator and the persisted localStorage mirror.
const pendingSlice = createSlice({
  name: "pending",
  initialState,
  reducers: {},
  extraReducers: (builder) => {
    builder
      .addCase(trackSubmission.pending, (state, action) => {
        const { uri, cid, kind, createdAt, scientificName, quiet } = action.meta.arg;
        const entry: PendingSubmission = {
          uri,
          cid,
          kind,
          createdAt: createdAt ?? Date.now(),
          ...(scientificName ? { scientificName } : {}),
          ...(quiet ? { quiet } : {}),
        };
        const existing = state.submissions.findIndex((s) => s.uri === uri);
        if (existing >= 0) state.submissions[existing] = entry;
        else state.submissions.push(entry);
        persist(state.submissions);
      })
      .addCase(trackSubmission.fulfilled, (state, action) => {
        state.submissions = state.submissions.filter((s) => s.uri !== action.meta.arg.uri);
        persist(state.submissions);
      })
      .addCase(trackSubmission.rejected, (state, action) => {
        state.submissions = state.submissions.filter((s) => s.uri !== action.meta.arg.uri);
        persist(state.submissions);
      });
  },
});

export default pendingSlice.reducer;

// Read patterns for the in-flight set live with the slice so the navbar
// indicator and the per-row tombstone styling share one definition of
// "pending" — keyed by the same stable atproto `uri`.

/** Number of submissions still being ingested (drives the TopBar indicator). */
export const selectPendingCount = (state: RootState): number => state.pending.submissions.length;

/** Selector: is the observation at `uri` a still-processing submission? */
export const selectIsPending =
  (uri: string) =>
  (state: RootState): boolean =>
    state.pending.submissions.some((s) => s.uri === uri);

/**
 * Whether `uri` is a freshly-submitted observation the ingester hasn't
 * confirmed yet — the tombstone rows render dimmed while this is true.
 * Returns a primitive, so the subscription stays cheap and churn-free.
 */
export function useIsPending(uri: string): boolean {
  return useSelector(selectIsPending(uri));
}
