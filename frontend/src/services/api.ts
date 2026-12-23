import type {
  User,
  AuthResponse,
  FeedResponse,
  Occurrence,
  TaxaResult,
  TaxaSearchResponse,
  TaxonDetail,
  GeoJSONFeatureCollection,
  FeedFilters,
  ExploreFeedResponse,
  HomeFeedResponse,
  ProfileFeedResponse,
  NotificationsResponse,
  OccurrenceDetailResponse,
  ValidateResponse,
  UserPreferencesResponse,
  UploadLimitResponse,
  UpdatePreferencesRequest,
  ExternalRecord,
} from "./types";
import type { InatAccountResponse } from "../bindings/InatAccountResponse";
import type { InatAuthorizeResponse } from "../bindings/InatAuthorizeResponse";
import type { CrosspostStatusResponse } from "../bindings/CrosspostStatusResponse";
import type { CreateCrosspostRequest } from "../bindings/CreateCrosspostRequest";
import type { PhotoOrderEntry } from "../bindings/PhotoOrderEntry";
import type { RankFallback } from "../bindings/RankFallback";

export const API_BASE = import.meta.env["VITE_API_URL"] || "";
const DEFAULT_PAGE_SIZE = "20";

/**
 * Extract an error message from a failed fetch response.
 * Tries to parse the response body as JSON and extract `.error`,
 * falling back to the provided default message if parsing fails.
 */
async function extractErrorMessage(response: Response, defaultMessage: string): Promise<string> {
  try {
    const body = await response.json();
    if (body.error && typeof body.error === "string") {
      return body.error;
    }
  } catch {
    // JSON parsing failed, fall through to default
  }
  return defaultMessage;
}

async function fetchApi<T>(url: string, errorMessage: string, init?: RequestInit): Promise<T> {
  const response = await fetch(url, init);
  if (!response.ok) {
    throw new Error(await extractErrorMessage(response, errorMessage));
  }
  return response.json();
}

/**
 * DELETE a resource and return the JSON body. Surfaces 401s as a
 * session-expired error so callers can prompt for re-login.
 */
async function deleteResource<T>(url: string, errorMessage: string): Promise<T> {
  const response = await fetch(url, {
    method: "DELETE",
    credentials: "include",
  });
  if (!response.ok) {
    if (response.status === 401) {
      throw new Error("Session expired, please log in again");
    }
    throw new Error(await extractErrorMessage(response, errorMessage));
  }
  return response.json();
}

/**
 * Who is signed in: `null` when the server says nobody is. Throws when it can't
 * be asked (offline, or a server error), which says nothing about the session.
 */
export async function checkAuth(): Promise<User | null> {
  const response = await fetch(`${API_BASE}/oauth/me`, {
    credentials: "include",
  });
  if (!response.ok) throw new Error(`Session check failed (${response.status})`);
  const data: AuthResponse = await response.json();
  return data.user ?? null;
}

export async function logout(): Promise<void> {
  await fetch(`${API_BASE}/oauth/logout`, {
    method: "POST",
    credentials: "include",
  });
}

export async function initiateLogin(handle: string): Promise<{ url: string }> {
  return fetchApi(
    `${API_BASE}/oauth/login?handle=${encodeURIComponent(handle)}`,
    "Failed to initiate login",
  );
}

export async function fetchFeed(cursor?: string): Promise<FeedResponse> {
  const params = new URLSearchParams({ limit: DEFAULT_PAGE_SIZE });
  if (cursor) {
    params.set("cursor", cursor);
  }

  return fetchApi(`${API_BASE}/api/occurrences/feed?${params}`, "Failed to load feed");
}

export async function fetchExploreFeed(
  cursor?: string,
  filters?: FeedFilters,
): Promise<ExploreFeedResponse> {
  const params = new URLSearchParams({ limit: DEFAULT_PAGE_SIZE });
  if (cursor) params.set("cursor", cursor);
  if (filters?.taxon) params.set("taxon", filters.taxon);
  if (filters?.kingdom) params.set("kingdom", filters.kingdom);
  if (filters?.startDate) params.set("startDate", filters.startDate);
  if (filters?.endDate) params.set("endDate", filters.endDate);
  if (filters?.quality?.length) params.set("quality", filters.quality.join(","));

  return fetchApi(`${API_BASE}/api/feeds/explore?${params}`, "Failed to load explore feed");
}

export async function fetchHomeFeed(cursor?: string): Promise<HomeFeedResponse> {
  // The home feed has no filter UI, so the Complete quality filter is always
  // applied — incomplete observations (missing date/location/media/etc.) stay
  // hidden from the signed-in landing view.
  const params = new URLSearchParams({ limit: DEFAULT_PAGE_SIZE, quality: "complete" });
  if (cursor) params.set("cursor", cursor);

  const response = await fetch(`${API_BASE}/api/feeds/home?${params}`, {
    credentials: "include",
  });
  if (!response.ok) {
    if (response.status === 401) {
      throw new Error("Authentication required");
    }
    throw new Error(await extractErrorMessage(response, "Failed to load home feed"));
  }

  return response.json();
}

export async function fetchProfileFeed(
  did: string,
  cursor?: string,
  type?: "observations" | "identifications",
): Promise<ProfileFeedResponse> {
  const params = new URLSearchParams({ limit: DEFAULT_PAGE_SIZE });
  if (cursor) params.set("cursor", cursor);
  if (type) params.set("type", type);

  return fetchApi(
    `${API_BASE}/api/profiles/${encodeURIComponent(did)}/feed?${params}`,
    "Failed to load profile feed",
  );
}

export async function fetchObservation(uri: string): Promise<OccurrenceDetailResponse | null> {
  try {
    const url = `${API_BASE}/api/occurrences/${encodeURIComponent(uri)}`;
    const response = await fetch(url);
    if (!response.ok) return null;
    return response.json();
  } catch (e) {
    console.error("fetchObservation error:", e);
    return null;
  }
}

// Poll fetchObservation until the predicate is satisfied. Used to wait for the
// ingester to catch up after a PDS write before the UI refetches or navigates
// — without this, callers would see stale data (pre-update row, ghost of a
// deleted record, missing new identification).
export async function pollObservation(
  uri: string,
  predicate: (result: OccurrenceDetailResponse | null) => boolean,
  { maxAttempts = 30, intervalMs = 1000 }: { maxAttempts?: number; intervalMs?: number } = {},
): Promise<boolean> {
  // Sequential polling by design
  for (let attempt = 0; attempt < maxAttempts; attempt++) {
    // eslint-disable-next-line no-await-in-loop
    const result = await fetchObservation(uri);
    if (predicate(result)) return true;
    // eslint-disable-next-line no-await-in-loop
    await new Promise((resolve) => setTimeout(resolve, intervalMs));
  }
  return false;
}

export async function fetchObservationsGeoJSON(bounds: {
  minLat: number;
  minLng: number;
  maxLat: number;
  maxLng: number;
}): Promise<GeoJSONFeatureCollection> {
  const params = new URLSearchParams({
    minLat: bounds.minLat.toString(),
    minLng: bounds.minLng.toString(),
    maxLat: bounds.maxLat.toString(),
    maxLng: bounds.maxLng.toString(),
  });

  return fetchApi(`${API_BASE}/api/occurrences/geojson?${params}`, "Failed to load observations");
}

export async function searchTaxa(query: string): Promise<TaxaResult[]> {
  if (query.length < 2) return [];

  const response = await fetch(`${API_BASE}/api/taxa/search?q=${encodeURIComponent(query)}`);
  if (!response.ok) return [];

  const data: TaxaSearchResponse = await response.json();
  return data.results || [];
}

/**
 * Validate a scientific name against the taxonomy backend. Returns the
 * authoritative TaxaResult when the name resolves to an existing taxon
 * (so callers can mark it as "Existing taxon" rather than "New taxon").
 */
export async function validateTaxon(
  name: string,
  kingdom?: string,
  signal?: AbortSignal,
): Promise<ValidateResponse | null> {
  const params = new URLSearchParams({ name });
  if (kingdom) params.set("kingdom", kingdom);
  const response = await fetch(`${API_BASE}/api/taxa/validate?${params}`, signal ? { signal } : {});
  if (!response.ok) return null;
  return response.json();
}

/** Fields accepted when creating or updating an occurrence record. */
export interface ObservationInput {
  scientificName?: string;
  latitude: number;
  longitude: number;
  coordinateUncertaintyInMeters?: number;
  organismQuantity?: string;
  organismQuantityType?: string;
  license?: string;
  eventDate: string;
  /**
   * Links to this same occurrence on other platforms. Sent as the record's
   * complete list — on an edit, omitting an entry removes it.
   */
  externalRecords?: ExternalRecord[];
  /**
   * The observer's own notes on the organism (dwc:occurrenceRemarks) and on
   * the time and place (dwc:eventRemarks). On an edit, omitting one removes it.
   */
  occurrenceRemarks?: string;
  eventRemarks?: string;
  images?: Array<{ data: string; mimeType: string }>;
  /** Also post a new observation to the user's linked iNaturalist account. */
  crosspostToInaturalist?: boolean;
  // Taxonomy fields
  taxonId?: string;
  taxonRank?: string;
  vernacularName?: string;
  kingdom?: string;
  phylum?: string;
  class?: string;
  order?: string;
  family?: string;
  genus?: string;
}

export async function submitObservation(
  data: ObservationInput & {
    /** One of the user's own observations whose photos this one shares. */
    duplicateOf?: string;
    photoOrder?: PhotoOrderEntry[];
    /**
     * The new observation's record key: a TID chosen once per draft and sent
     * on every attempt, so a retry updates what an earlier attempt created
     * instead of creating it again.
     */
    rkey?: string;
  },
): Promise<{ uri: string; cid: string }> {
  return fetchApi(`${API_BASE}/api/occurrences`, "Failed to submit", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    credentials: "include",
    body: JSON.stringify(data),
  });
}

export async function updateObservation(
  data: ObservationInput & {
    uri: string;
    retainedBlobCids?: string[];
    photoOrder?: PhotoOrderEntry[];
  },
): Promise<{ uri: string; cid: string }> {
  return fetchApi(`${API_BASE}/api/occurrences`, "Failed to update", {
    method: "PUT",
    headers: { "Content-Type": "application/json" },
    credentials: "include",
    body: JSON.stringify(data),
  });
}

export async function deleteObservation(uri: string): Promise<{ success: boolean }> {
  return deleteResource(
    `${API_BASE}/api/occurrences/${encodeURIComponent(uri)}`,
    "Failed to delete observation",
  );
}

export async function deleteIdentification(uri: string): Promise<{ success: boolean }> {
  return deleteResource(
    `${API_BASE}/api/identifications/${encodeURIComponent(uri)}`,
    "Failed to delete identification",
  );
}

export function getImageUrl(path: string): string {
  // Already-complete URLs pass through untouched — notably the inline `data:`
  // preview an optimistic tombstone row carries before the ingester returns the
  // real `/media/blob/...` path. Only API-relative paths get the base prepended.
  if (/^(?:data:|blob:|https?:)/.test(path)) return path;
  return `${API_BASE}${path}`;
}

export async function submitIdentification(data: {
  occurrenceUri: string;
  occurrenceCid: string;
  scientificName: string;
  taxonRank?: string;
  kingdom?: string;
  taxonId?: string;
}): Promise<{ uri: string; cid: string }> {
  return fetchApi(`${API_BASE}/api/identifications`, "Failed to submit identification", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    credentials: "include",
    body: JSON.stringify(data),
  });
}

export async function submitComment(data: {
  occurrenceUri: string;
  occurrenceCid: string;
  body: string;
  replyToUri?: string;
  replyToCid?: string;
}): Promise<{ uri: string; cid: string }> {
  return fetchApi(`${API_BASE}/api/comments`, "Failed to submit comment", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    credentials: "include",
    body: JSON.stringify(data),
  });
}

/**
 * Fetch taxon details. Supports:
 * - kingdom + name: fetchTaxon("Plantae", "Quercus alba")
 * - kingdom only: fetchTaxon("Plantae")
 * - legacy ID: fetchTaxon("gbif:12345")
 */
export async function fetchTaxon(kingdomOrId: string, name?: string): Promise<TaxonDetail | null> {
  let url: string;
  if (name) {
    url = `${API_BASE}/api/taxa/${encodeURIComponent(kingdomOrId)}/${encodeURIComponent(name)}`;
  } else {
    url = `${API_BASE}/api/taxa/${encodeURIComponent(kingdomOrId)}`;
  }
  const response = await fetch(url);
  if (response.status === 404) return null;
  if (!response.ok) {
    throw new Error(`Failed to load taxon (${response.status})`);
  }
  return response.json();
}

/**
 * Fetch observations for a taxon. Supports:
 * - kingdom + name: fetchTaxonObservations("Plantae", "Quercus alba", cursor?)
 * - kingdom only: fetchTaxonObservations("Plantae", undefined, cursor?)
 * - legacy ID: fetchTaxonObservations("gbif:12345", undefined, cursor?)
 */
export async function fetchTaxonObservations(
  kingdomOrId: string,
  name?: string,
  cursor?: string,
): Promise<{ occurrences: Occurrence[]; cursor?: string }> {
  const params = new URLSearchParams({ limit: DEFAULT_PAGE_SIZE });
  if (cursor) params.set("cursor", cursor);

  let url: string;
  if (name) {
    url = `${API_BASE}/api/taxa/${encodeURIComponent(kingdomOrId)}/${encodeURIComponent(name)}/occurrences?${params}`;
  } else {
    url = `${API_BASE}/api/taxa/${encodeURIComponent(kingdomOrId)}/occurrences?${params}`;
  }

  return fetchApi(url, "Failed to fetch taxon observations");
}

/**
 * Fetch children of a taxon (for tree lazy-loading).
 */
/** How many children the taxon tree fetches per page. */
export const TAXON_CHILDREN_PAGE_SIZE = 50;

export interface TaxonChildrenPage {
  children: TaxaResult[];
  /** Whether there are more children at `offset + limit`. */
  hasMore: boolean;
}

/**
 * Fetch one page of a taxon's children. `offset` counts the taxonomy's own
 * entries, so advance it by `limit` rather than by `children.length` (the
 * server drops unaccepted/duplicate names, so a page can come back short).
 */
export async function fetchTaxonChildren(
  kingdom: string,
  name: string,
  offset = 0,
  limit = TAXON_CHILDREN_PAGE_SIZE,
): Promise<TaxonChildrenPage> {
  const params = new URLSearchParams({ offset: String(offset), limit: String(limit) });
  const url = `${API_BASE}/api/taxa/${encodeURIComponent(kingdom)}/${encodeURIComponent(name)}/children?${params}`;
  const response = await fetch(url);
  if (!response.ok) {
    throw new Error(await extractErrorMessage(response, "Failed to fetch taxon children"));
  }
  const children: TaxaResult[] = await response.json();
  return { children, hasMore: response.headers.get("x-has-more") === "true" };
}

export async function likeObservation(
  occurrenceUri: string,
  occurrenceCid: string,
): Promise<{ uri: string; cid: string }> {
  return fetchApi(`${API_BASE}/api/likes`, "Failed to like observation", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    credentials: "include",
    body: JSON.stringify({ occurrenceUri, occurrenceCid }),
  });
}

// ============================================================================
// Notification API Functions
// ============================================================================

export async function fetchNotifications(cursor?: string): Promise<NotificationsResponse> {
  const params = new URLSearchParams({ limit: DEFAULT_PAGE_SIZE });
  if (cursor) params.set("cursor", cursor);

  return fetchApi(`${API_BASE}/api/notifications?${params}`, "Failed to load notifications", {
    credentials: "include",
  });
}

export async function fetchUnreadCount(): Promise<{ count: number }> {
  return fetchApi(`${API_BASE}/api/notifications/unread-count`, "Failed to fetch unread count", {
    credentials: "include",
  });
}

export async function markNotificationRead(id?: number): Promise<{ success: boolean }> {
  return fetchApi(`${API_BASE}/api/notifications/read`, "Failed to mark notification read", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    credentials: "include",
    body: JSON.stringify(id !== undefined ? { id } : {}),
  });
}

// ============================================================================
// Service Status API Functions
// ============================================================================

/**
 * `awake`/`asleep` for services that scale to zero when unused; `up`/`down`
 * for always-on ones (the ingester and the database).
 */
export type ServiceState = "awake" | "asleep" | "up" | "down";

export interface ServiceStatus {
  id: string;
  name: string;
  description: string;
  state: ServiceState;
  /** Instances running. Absent for the database. */
  instances?: number;
  /** Of `instances`, how many are handling a request right now. */
  activeInstances?: number;
}

export interface ServiceStatusResponse {
  services: ServiceStatus[];
  /** When the metrics were read. Instance counts trail this by ~3 minutes. */
  checkedAt: string;
}

export async function fetchServiceStatus(): Promise<ServiceStatusResponse> {
  return fetchApi(`${API_BASE}/api/status`, "Couldn't load service status");
}

// ============================================================================
// User Preferences API Functions
// ============================================================================

export async function fetchUserPreferences(): Promise<UserPreferencesResponse> {
  return fetchApi(`${API_BASE}/api/user/preferences`, "Failed to load preferences", {
    credentials: "include",
  });
}

export async function fetchUploadLimit(): Promise<UploadLimitResponse> {
  return fetchApi(`${API_BASE}/api/user/upload-limit`, "Failed to load upload limit", {
    credentials: "include",
  });
}

export async function updateUserPreferences(
  prefs: UpdatePreferencesRequest,
): Promise<{ success: boolean }> {
  return fetchApi(`${API_BASE}/api/user/preferences`, "Failed to update preferences", {
    method: "PUT",
    headers: { "Content-Type": "application/json" },
    credentials: "include",
    body: JSON.stringify(prefs),
  });
}

// ============================================================================
// iNaturalist cross-posting API Functions
// ============================================================================

export async function fetchInatAccount(): Promise<InatAccountResponse> {
  return fetchApi(`${API_BASE}/api/inat/account`, "Failed to load iNaturalist account", {
    credentials: "include",
  });
}

/** Get the iNaturalist authorize URL to send the user to. */
export async function startInatLink(): Promise<InatAuthorizeResponse> {
  return fetchApi(`${API_BASE}/api/inat/authorize`, "Couldn't start connecting to iNaturalist", {
    credentials: "include",
  });
}

export async function unlinkInatAccount(): Promise<{ success: boolean }> {
  return deleteResource(`${API_BASE}/api/inat/account`, "Couldn't disconnect iNaturalist");
}

export async function fetchCrosspostStatus(uri: string): Promise<CrosspostStatusResponse> {
  return fetchApi(
    `${API_BASE}/api/inat/crosspost/${encodeURIComponent(uri)}`,
    "Failed to load iNaturalist status",
    { credentials: "include" },
  );
}

/** Queue one of the viewer's observations for posting to iNaturalist. */
export async function crosspostObservation(uri: string): Promise<CrosspostStatusResponse> {
  const body: CreateCrosspostRequest = { uri };
  return fetchApi(`${API_BASE}/api/inat/crosspost`, "Couldn't post to iNaturalist", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    credentials: "include",
    body: JSON.stringify(body),
  });
}

// ============================================================================
// Species Identification API Functions
// ============================================================================

export interface SpeciesSuggestion {
  scientificName: string;
  confidence: number;
  commonName?: string;
  kingdom?: string;
  phylum?: string;
  class?: string;
  order?: string;
  family?: string;
  genus?: string;
  /**
   * Whether this species' iNat range covers the request lat/lon. Omitted
   * when the server couldn't form an opinion (no coordinates, no geo
   * index, or the request location is outside any mapped H3 cell).
   */
  inRange?: boolean;
  /**
   * Set when the visual ID match's scientific name resolved to a known GBIF
   * taxon. The frontend treats this like an autocomplete pick: matchedTaxon
   * is set, so the kingdom and rank fields disappear and the indicator
   * shows "Existing taxon".
   */
  taxonMatch?: TaxaResult;
}

/**
 * The rank the server falls back to when no single species is confident,
 * e.g. the genus *Bombus* when the model can't tell bumble bees apart.
 * `confidence` is the share of the model's probability on species in this
 * taxon, so it isn't on the same scale as a suggestion's `confidence`.
 */
export interface IdentifyFallback extends RankFallback {
  commonName?: string;
  /** Set when the name resolved to a known GBIF taxon, as for suggestions. */
  taxonMatch?: TaxaResult;
}

export interface IdentifyResponse {
  suggestions: SpeciesSuggestion[];
  /** Absent when a species is confident enough, or no broader rank is. */
  fallback?: IdentifyFallback;
  modelVersion: string;
  inferenceTimeMs: number;
}

export interface SpeciesIdStatus {
  /** A warm instance answered; an identify request will be fast. */
  ready: boolean;
  /** When cold: rough seconds until an identify request would complete. */
  estimatedSeconds?: number;
}

/**
 * Check whether the species-id service is warm. When it isn't, the check
 * itself starts it booting, so call this as soon as a flow will need an ID.
 */
export async function getSpeciesIdStatus(live = false): Promise<SpeciesIdStatus> {
  const query = live ? "?live=true" : "";
  return fetchApi(`${API_BASE}/api/species-id/status${query}`, "Species ID status failed", {
    credentials: "include",
  });
}

export async function identifySpecies(data: {
  image: string;
  latitude?: number;
  longitude?: number;
  limit?: number;
  /**
   * Region of the image to identify, as fractions (0–1) of the displayed
   * image's width and height from the top-left. Omit to use the whole image.
   */
  crop?: { x: number; y: number; width: number; height: number };
  /**
   * Route to the faster live-loop model (ViT-L). The continuous camera preview
   * sets this; the upload/capture re-ID leaves it unset so it gets the
   * full-accuracy model.
   */
  live?: boolean;
}): Promise<IdentifyResponse> {
  return fetchApi(`${API_BASE}/api/species-id`, "Species identification failed", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    credentials: "include",
    body: JSON.stringify(data),
  });
}

/**
 * Have the server convert a HEIC/HEIF photo to JPEG, for browsers that can't
 * decode HEIC themselves. Resolves to the raw `Response` so the caller can
 * tell "not supported here" (503) apart from a bad file; rejects when offline.
 */
export async function convertHeicOnServer(file: Blob): Promise<Response> {
  return fetch(`${API_BASE}/api/media/heic-to-jpeg`, {
    method: "POST",
    headers: { "Content-Type": "application/octet-stream" },
    credentials: "include",
    body: file,
  });
}

export async function unlikeObservation(occurrenceUri: string): Promise<{ success: boolean }> {
  return fetchApi(`${API_BASE}/api/likes`, "Failed to unlike observation", {
    method: "DELETE",
    headers: { "Content-Type": "application/json" },
    credentials: "include",
    body: JSON.stringify({ occurrenceUri }),
  });
}
