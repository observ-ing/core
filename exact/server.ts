// The dev server app.ts reads (API). Two modes:
//   APPVIEW=https://observ.ing bun server.ts   proxy /api/*, /media/* and /oauth/* to a real appview
//   bun server.ts                              answer from fixtures/ (recorded by record.ts), and
//                                              sign in one fake person, as the appview's app
//                                              sign-in would (GET /oauth/app/login, POST /oauth/app/token)
// The proxy sends CORS headers of its own, so no appview has to allow Exact's dev origin.
import recorded from './fixtures/api.json' with { type: 'json' };
import { fixtureKey } from './fixture-key.ts';
import { API } from './app.ts';

// exact's test runner starts the server on an empty database it names in DB; this one keeps no database.
void process.env.DB;
const UPSTREAM = process.env.APPVIEW?.replace(/\/$/, '');
const CORS = {
  'access-control-allow-origin': '*',
  'access-control-allow-headers': 'authorization, content-type',
  'access-control-allow-methods': 'GET, POST, PUT, DELETE, OPTIONS',
};
const { hostname, port } = new URL(API);

async function proxy(req: Request): Promise<Response> {
  const url = new URL(req.url);
  const upstream = await fetch(`${UPSTREAM}${url.pathname}${url.search}`, {
    method: req.method,
    headers: Object.fromEntries(
      ['accept', 'authorization', 'content-type', 'cookie'].flatMap((h) => (req.headers.get(h) ? [[h, req.headers.get(h)!]] : [])),
    ),
    body: req.method === 'GET' || req.method === 'HEAD' ? undefined : await req.arrayBuffer(),
    // Sign-in answers with redirects and cookies the browser must see itself.
    redirect: 'manual',
  });
  const headers = new Headers(CORS);
  for (const h of ['content-type', 'cache-control', 'etag', 'last-modified', 'location']) {
    const v = upstream.headers.get(h);
    if (v) headers.set(h, v);
  }
  for (const c of upstream.headers.getSetCookie()) headers.append('set-cookie', c);
  return new Response(upstream.body, { status: upstream.status, headers });
}

// Recorded responses, by the request that asked for them (record.ts).
const RECORDED = recorded as Record<string, unknown>;
const PLACEHOLDERS = ['amanita', 'cardinal', 'fern', 'monarch', 'oak', 'redeft'];
// A recorded photo's URL names its blob CID: answer with a placeholder PNG
// picked from it, so tests run offline and on hosts with no JPEG decoder.
function placeholder(cid: string): Response {
  let h = 0;
  for (const c of cid) h = (h * 31 + c.charCodeAt(0)) >>> 0;
  const name = PLACEHOLDERS[h % PLACEHOLDERS.length];
  return new Response(Bun.file(`${import.meta.dir}/assets/photos/${name}.png`), { headers: { ...CORS, 'content-type': 'image/png' } });
}

// The fake appview's sign-in: one person, codes and sessions kept in memory.
const PERSON = { did: 'did:plc:fixturenaturalist', handle: 'naturalist.test', displayName: 'Test Naturalist' };
const codes = new Map<string, { challenge: string; redirect: string }>();
const sessions = new Set<string>();
const random = () => Buffer.from(crypto.getRandomValues(new Uint8Array(24))).toString('base64url');
const bearer = (req: Request) => req.headers.get('authorization')?.replace(/^Bearer /, '') ?? '';
const signedIn = (req: Request) => sessions.has(bearer(req));
// Where the appview may send a code: the web host's callback page, or the native app's scheme.
const allowedRedirect = (uri: string) => /^http:\/\/127\.0\.0\.1:\d+\/\.exact\/auth\/callback$/.test(uri) || uri === 'ing.observ.exact:/oauth';

// What the fake person has done, laid over the recorded observations.
type Detail = { occurrence: { uri: string; observer: unknown; likeCount?: number; viewerHasLiked?: boolean; identificationCount: number };
  identifications: { uri: string }[]; comments: unknown[] };
const likes = new Set<string>();
const deleted = new Set<string>();
const overlays = new Map<string, { identifications: { uri: string }[]; comments: unknown[] }>();
// The date and place each of the fake person's identifications was based on, to
// say what was edited since, as the appview does from the version it pins.
const basedOn = new Map<string, Record<string, string>>();
const evidence = (o: { eventDate?: unknown; location?: unknown }) => ({ eventDate: JSON.stringify(o.eventDate), location: JSON.stringify(o.location) });
const added = (uri: string) => overlays.get(uri) ?? overlays.set(uri, { identifications: [], comments: [] }).get(uri)!;
// The fake person owns this recorded observation, so deleting it can be tested.
const OWN = '3mzvx3lfxlr22';
function overlay(d: Detail, viewer: boolean): Detail {
  const o = d.occurrence;
  const extra = overlays.get(o.uri) ?? { identifications: [], comments: [] };
  const liked = viewer && likes.has(o.uri);
  const now = Object.entries(evidence(o));
  const identifications = [...d.identifications, ...extra.identifications.map((i) => ({
    ...i, changedSinceId: now.filter(([field, value]) => basedOn.get(i.uri)?.[field] !== value).map(([field]) => field) }))];
  return {
    occurrence: { ...o, ...(o.uri.endsWith(`/${OWN}`) ? { observer: PERSON } : {}), viewerHasLiked: liked,
      likeCount: (o.likeCount ?? 0) + (liked ? 1 : 0), identificationCount: identifications.length },
    identifications,
    comments: [...d.comments, ...extra.comments],
  };
}
type CreateBody = { latitude?: number; longitude?: number; coordinateUncertaintyInMeters?: number; eventDate?: string;
  images?: { data: string; mimeType: string }[]; license?: string; scientificName?: string; taxonRank?: string; kingdom?: string;
  occurrenceRemarks?: string; organismQuantity?: string; organismQuantityType?: string;
  externalRecords?: { uri: string; service?: string }[];
  duplicateOf?: string; photoOrder?: ({ retained: string } | { new: number })[]; eventRemarks?: string };
const createdOnes = new Map<string, CreateBody>();
// A duplicate's photos: the ones it shares with the observation it duplicates,
// by blob CID, and its own, in its `photoOrder`, as the appview resolves them.
const createdImages = new Map<string, { url: string; license?: string }[]>();
let lastCreate: CreateBody | null = null;
// Edits to recorded observations: the request, laid over the record as the
// appview's ingester would, with a new CID.
type UpdateBody = CreateBody & { uri: string; retainedBlobCids?: string[] };
const edits = new Map<string, UpdateBody>();
let lastUpdate: UpdateBody | null = null;
function edited(d: Detail, r: UpdateBody): Detail {
  const o = d.occurrence as Record<string, unknown> & Detail['occurrence'];
  const had = (o.images ?? []) as { url: string }[];
  // A portrait photo's CID says so, so a test can tell which photo went where.
  const added = (r.images ?? []).map((img, i) => ({ url: `/media/blob/${PERSON.did}/bafyedit${i}${isPortrait(img.data) ? 'portrait' : ''}`, license: r.license }));
  // With a `photoOrder` it alone says which photos stay and in what order, as the appview's (#1085).
  const images = (r.photoOrder
    ? r.photoOrder.flatMap((e) => ('retained' in e ? had.filter((img) => img.url.split('/').at(-1) === e.retained) : added.slice(e.new, e.new + 1)))
    : had.filter((img) => r.retainedBlobCids?.includes(img.url.split('/').at(-1) ?? '')).concat(added as never[])) as never[];
  return { ...d, occurrence: { ...o, cid: `bafyedited${edits.size}`, eventDate: r.eventDate, occurrenceRemarks: r.occurrenceRemarks,
    organismQuantity: r.organismQuantity, organismQuantityType: r.organismQuantityType, externalRecords: r.externalRecords ?? [],
    location: { latitude: r.latitude, longitude: r.longitude, uncertaintyMeters: r.coordinateUncertaintyInMeters }, images,
    ...(r.scientificName ? { effectiveTaxonomy: { scientificName: r.scientificName, rank: r.taxonRank, kingdom: r.kingdom } } : {}) } };
}
const isJpeg = (base64: string) => { try { const b = Buffer.from(base64, 'base64'); return b[0] === 0xff && b[1] === 0xd8; } catch { return false; } };
// Whether a JPEG is taller than it is wide, read from its frame header.
function isPortrait(base64: string) {
  const b = Buffer.from(base64, 'base64');
  for (let i = 2; i + 9 < b.length && b[i] === 0xff; i += 2 + b.readUInt16BE(i + 2)) {
    const marker = b[i + 1];
    if (marker >= 0xc0 && marker <= 0xcf && marker !== 0xc4 && marker !== 0xc8 && marker !== 0xcc) {
      return b.readUInt16BE(i + 5) > b.readUInt16BE(i + 7);
    }
  }
  return false;
}
// As the appview's ingester does, a made observation is indexed before the
// identification its name was sent as (#1013): here its first two reads find
// it unidentified. Counted in reads, not time, as the tests' clock is their own.
const reads = new Map<string, number>();
const ID_AFTER_READS = 2;
// A made observation, answered the way the appview answers a recorded one.
function createdDetail(uri: string, r: CreateBody) {
  const named = !!r.scientificName && (reads.get(uri) ?? 0) > ID_AFTER_READS;
  return {
    occurrence: {
      uri, cid: 'bafyfixture', observer: PERSON, identificationCount: named ? 1 : 0,
      effectiveTaxonomy: named ? { scientificName: r.scientificName, rank: r.taxonRank, kingdom: r.kingdom } : undefined,
      eventDate: r.eventDate, location: { latitude: r.latitude, longitude: r.longitude, uncertaintyMeters: r.coordinateUncertaintyInMeters },
      occurrenceRemarks: r.occurrenceRemarks, organismQuantity: r.organismQuantity, organismQuantityType: r.organismQuantityType,
      images: createdImages.get(uri) ?? (r.images ?? []).map((_, i) => ({ url: `/media/blob/${PERSON.did}/bafynew${i}`, license: r.license })),
      externalRecords: r.externalRecords ?? [], createdAt: new Date().toISOString(), likeCount: 0,
      qualityIssues: named ? [] : ['NO_CONSENSUS_ID'],
    },
    identifications: named
      ? [{ identifier: PERSON, uri: `${uri}-id`, cid: 'bafyfixture', did: PERSON.did, subject_uri: uri, subject_cid: 'bafyfixture',
        scientific_name: r.scientificName, taxon_rank: r.taxonRank, kingdom: r.kingdom,
        date_identified: new Date().toISOString() }]
      : [],
    comments: [],
  };
}
const OTHER = { did: 'did:plc:fixtureother', handle: 'another.test', displayName: 'Another Naturalist' };
const LOON = 'at://did:plc:jt6xegjm6ba2lt34aztyi2mn/bio.lexicons.temp.v0-1.occurrence/3mzucjhpluy22';
const NOTIFICATIONS = [
  { id: 2, actorDid: OTHER.did, kind: 'comment', subjectUri: LOON, createdAt: '2026-11-09T20:00:00Z', actor: OTHER },
  { id: 1, actorDid: OTHER.did, kind: 'identification', subjectUri: LOON, createdAt: '2026-11-08T20:00:00Z', actor: OTHER },
];
const read = new Set<number>();
const preferences = { defaultLicense: null as string | null, basemap: null,
  crosspostInaturalist: null as boolean | null, crosspostInaturalistRequirePhotos: null as boolean | null,
  scientificNameFirst: null as boolean | null };
// iNaturalist: the linked account, links in progress and each observation's cross-post.
let inatLogin: string | null = null;
const inatLinks = new Map<string, string>(); // state → the app's callback
const crossposts = new Map<string, { status: string; inatUrl: string | null }>();
const unauthorized = () => Response.json({ error: 'Not signed in' }, { status: 401, headers: CORS });

const fixtures: Record<string, (req: Request & { params: Record<string, string> }) => Response | Promise<Response>> = {
  '/oauth/app/login': (req) => {
    const q = new URL(req.url).searchParams;
    const redirect = q.get('redirect_uri') ?? '';
    if (!allowedRedirect(redirect) || q.get('code_challenge_method') !== 'S256' || !q.get('code_challenge') || !q.get('state') || !q.get('handle')) {
      return new Response('Bad app sign-in request', { status: 400 });
    }
    const back = new URL(redirect);
    back.searchParams.set('state', q.get('state')!);
    // The handle "decline.test" stands for someone who declines on their server's page.
    if (q.get('handle') === 'decline.test') back.searchParams.set('error', 'access_denied');
    else {
      const code = random();
      codes.set(code, { challenge: q.get('code_challenge')!, redirect });
      back.searchParams.set('code', code);
    }
    return Response.redirect(back.toString(), 303);
  },
  '/oauth/app/token': async (req) => {
    const { code, code_verifier } = (await req.json()) as { code?: string; code_verifier?: string };
    const pending = code ? codes.get(code) : undefined;
    if (code) codes.delete(code); // one use, right or wrong
    const digest = new Uint8Array(await crypto.subtle.digest('SHA-256', new TextEncoder().encode(code_verifier ?? '')));
    if (!pending || Buffer.from(digest).toString('base64url') !== pending.challenge) {
      return Response.json({ error: 'invalid_grant' }, { status: 400, headers: CORS });
    }
    const token = random();
    sessions.add(token);
    return Response.json({ token, did: PERSON.did }, { headers: CORS });
  },
  '/oauth/me': (req) => Response.json({ user: signedIn(req) ? PERSON : null }, { headers: CORS }),
  '/oauth/logout': (req) => {
    sessions.delete(bearer(req));
    return Response.json({ success: true }, { headers: CORS });
  },
  // Writes, kept in memory for the fake person (see `overlay`).
  '/api/likes': async (req) => {
    if (!signedIn(req)) return unauthorized();
    const { occurrenceUri } = (await req.json()) as { occurrenceUri: string };
    if (req.method === 'POST') likes.add(occurrenceUri); else likes.delete(occurrenceUri);
    return Response.json({ success: true }, { headers: CORS });
  },
  '/api/comments': async (req) => {
    if (!signedIn(req)) return unauthorized();
    const { occurrenceUri, occurrenceCid, body } = (await req.json()) as { occurrenceUri: string; occurrenceCid: string; body: string };
    const uri = `at://${PERSON.did}/bio.lexicons.temp.v0-1.comment/${random()}`;
    added(occurrenceUri).comments.push({ commenter: PERSON, uri, cid: 'bafyfixture', did: PERSON.did, subject_uri: occurrenceUri,
      subject_cid: occurrenceCid, body, created_at: new Date().toISOString() });
    return Response.json({ success: true, uri, cid: 'bafyfixture' }, { headers: CORS });
  },
  '/api/identifications': async (req) => {
    if (!signedIn(req)) return unauthorized();
    const r = (await req.json()) as { occurrenceUri: string; occurrenceCid: string; scientificName: string; taxonRank?: string; kingdom?: string; taxonId?: string };
    const uri = `at://${PERSON.did}/bio.lexicons.temp.v0-1.identification/${random()}`;
    added(r.occurrenceUri).identifications.push({ identifier: PERSON, uri, cid: 'bafyfixture', did: PERSON.did, subject_uri: r.occurrenceUri,
      subject_cid: r.occurrenceCid, scientific_name: r.scientificName, taxon_rank: r.taxonRank, kingdom: r.kingdom,
      taxon_id: r.taxonId, date_identified: new Date().toISOString() });
    const recorded = RECORDED[`/api/occurrences/${r.occurrenceUri}`] as Detail | undefined;
    const edit = edits.get(r.occurrenceUri);
    if (recorded) basedOn.set(uri, evidence((edit ? edited(recorded, edit) : recorded).occurrence));
    return Response.json({ success: true, uri, cid: 'bafyfixture' }, { headers: CORS });
  },
  '/api/identifications/*': (req) => {
    if (!signedIn(req)) return unauthorized();
    const uri = decodeURIComponent(new URL(req.url).pathname.slice('/api/identifications/'.length));
    for (const a of overlays.values()) a.identifications = a.identifications.filter((i) => i.uri !== uri);
    return Response.json({ success: true }, { headers: CORS });
  },
  // A new observation: refused unless it has what the appview requires and
  // every photo is a JPEG, so the tests see what the app really sent.
  '/api/occurrences': async (req) => {
    if (!signedIn(req)) return unauthorized();
    if (req.method === 'PUT') {
      const r = (await req.json()) as UpdateBody;
      if (!r.uri?.endsWith(`/${OWN}`)) return Response.json({ error: 'You can only edit your own records' }, { status: 403, headers: CORS });
      if ((r.images ?? []).some((i) => i.mimeType !== 'image/jpeg' || !isJpeg(i.data))) {
        return Response.json({ error: 'every image must be a JPEG' }, { status: 400, headers: CORS });
      }
      lastUpdate = r;
      edits.set(r.uri, r);
      return Response.json({ uri: r.uri, cid: `bafyedited${edits.size}` }, { headers: CORS });
    }
    const r = (await req.json()) as CreateBody;
    const problem =
      typeof r.latitude !== 'number' || typeof r.longitude !== 'number' ? 'latitude and longitude are required'
      : (r.images ?? []).some((i) => i.mimeType !== 'image/jpeg' || !isJpeg(i.data)) ? 'every image must be a JPEG'
      // A date or an interval of them, as the appview takes.
      : r.eventDate && r.eventDate.split('/').some((d) => Number.isNaN(Date.parse(d))) ? 'eventDate must be a date'
      : '';
    if (problem) return Response.json({ error: problem }, { status: 400, headers: CORS });
    if (r.duplicateOf && !r.duplicateOf.endsWith(`/${OWN}`)) {
      return Response.json({ error: 'You can only duplicate your own records' }, { status: 403, headers: CORS });
    }
    const rkey = `new${createdOnes.size + 1}`;
    const uri = `at://${PERSON.did}/bio.lexicons.temp.v0-1.occurrence/${rkey}`;
    lastCreate = r;
    createdOnes.set(uri, r);
    if (r.duplicateOf) {
      const key = `/api/occurrences/${r.duplicateOf}`;
      const edit = edits.get(r.duplicateOf);
      const source = edit ? edited(RECORDED[key] as Detail, edit) : RECORDED[key] as Detail;
      const had = ((source.occurrence as { images?: { url: string; license?: string }[] }).images ?? []);
      const own = (r.images ?? []).map((_, i) => ({ url: `/media/blob/${PERSON.did}/bafynew${i}`, license: r.license }));
      createdImages.set(uri, (r.photoOrder ?? had.map((img) => ({ retained: img.url.split('/').at(-1) ?? '' })))
        .flatMap((e) => ('retained' in e ? had.filter((img) => img.url.split('/').at(-1) === e.retained).slice(0, 1) : own.slice(e.new, e.new + 1))));
    }
    if ((r as { crosspostToInaturalist?: boolean }).crosspostToInaturalist && inatLogin) crossposts.set(uri, { status: 'pending', inatUrl: null });
    return Response.json({ success: true, uri, cid: 'bafyfixture' }, { headers: CORS });
  },
  // What the test made last, for a test to read back (`request GET "/__fixture/last-create"`).
  '/__fixture/last-update': () => Response.json(lastUpdate ? { ...lastUpdate, images: (lastUpdate.images ?? []).length } : null, { headers: CORS }),
  '/__fixture/last-create': () => Response.json(lastCreate ? { ...lastCreate, images: (lastCreate.images ?? []).length } : null, { headers: CORS }),
  '/api/occurrences/*': (req) => {
    const uri = decodeURIComponent(new URL(req.url).pathname.slice('/api/occurrences/'.length));
    const made = createdOnes.get(uri);
    if (made && req.method === 'GET') {
      reads.set(uri, (reads.get(uri) ?? 0) + 1);
      return Response.json(createdDetail(uri, made), { headers: CORS });
    }
    if (req.method === 'DELETE') {
      if (!signedIn(req)) return unauthorized();
      if (!uri.endsWith(`/${OWN}`)) return Response.json({ error: 'You can only delete your own observations' }, { status: 403, headers: CORS });
      deleted.add(uri);
      return Response.json({ success: true }, { headers: CORS });
    }
    if (deleted.has(uri)) return Response.json({ error: 'Occurrence not found' }, { status: 404, headers: CORS });
    const key = fixtureKey(new URL(req.url));
    if (!(key in RECORDED)) return Response.json({ error: `No fixture for ${key}` }, { status: 404, headers: CORS });
    const edit = edits.get(uri);
    const d = edit ? edited(RECORDED[key] as Detail, edit) : RECORDED[key] as Detail;
    return Response.json(overlay(d, signedIn(req)), { headers: CORS });
  },
  '/api/notifications': (req) => signedIn(req)
    ? Response.json({ notifications: NOTIFICATIONS.map((n) => ({ ...n, read: read.has(n.id) })) }, { headers: CORS })
    : unauthorized(),
  '/api/notifications/unread-count': (req) => signedIn(req)
    ? Response.json({ count: NOTIFICATIONS.filter((n) => !read.has(n.id)).length }, { headers: CORS })
    : unauthorized(),
  '/api/notifications/read': async (req) => {
    if (!signedIn(req)) return unauthorized();
    const { id } = (await req.json()) as { id?: number };
    for (const n of NOTIFICATIONS) if (id === undefined || n.id === id) read.add(n.id);
    return Response.json({ success: true }, { headers: CORS });
  },
  '/api/user/upload-limit': (req) => signedIn(req)
    ? Response.json({ maxImageBytes: 1_000_000, limitedByPds: false }, { headers: CORS })
    : unauthorized(),
  // The model's answer: a confident newt for any landscape photo; for a
  // portrait one (fixtures/oak-portrait.jpg), no confident species but the
  // genus Quercus, as the appview sends when the model can't tell oaks apart.
  '/api/species-id': async (req) => {
    if (!signedIn(req)) return unauthorized();
    const { image } = (await req.json()) as { image?: string };
    if (!image || !isJpeg(image)) return Response.json({ error: 'image must be a base64 JPEG' }, { status: 400, headers: CORS });
    if (isPortrait(image)) return Response.json({ modelVersion: 'fixture', inferenceTimeMs: 1, suggestions: [
      { scientificName: 'Quercus agrifolia', commonName: 'Coast Live Oak', confidence: 0.31, kingdom: 'Plantae', inRange: true },
      { scientificName: 'Quercus lobata', commonName: 'Valley Oak', confidence: 0.28, kingdom: 'Plantae', inRange: true },
    ], fallback: {
      rank: 'genus', scientificName: 'Quercus', confidence: 0.72, commonName: 'Oaks',
      kingdom: 'Plantae', phylum: 'Tracheophyta', class: 'Magnoliopsida', order: 'Fagales', family: 'Fagaceae',
      taxonMatch: { id: 'Plantae/Quercus', scientificName: 'Quercus', commonName: 'Oaks', rank: 'genus', kingdom: 'Plantae', source: 'gbif' },
    } }, { headers: CORS });
    return Response.json({ modelVersion: 'fixture', inferenceTimeMs: 1, suggestions: [
      { scientificName: 'Notophthalmus viridescens', commonName: 'Eastern Newt', confidence: 0.91, kingdom: 'Animalia', inRange: false,
        taxonMatch: { id: 'Animalia/Notophthalmus viridescens', scientificName: 'Notophthalmus viridescens', commonName: 'Eastern Newt',
          rank: 'species', kingdom: 'Animalia', source: 'gbif', photoUrl: 'http://127.0.0.1:8787/media/thumb/did:plc:fixture/bafynewt' } },
      { scientificName: 'Taricha torosa', commonName: 'California Newt', confidence: 0.06, kingdom: 'Animalia', inRange: true },
    ] }, { headers: CORS });
  },
  '/api/user/preferences': async (req) => {
    if (!signedIn(req)) return unauthorized();
    if (req.method === 'PUT') {
      const body = (await req.json()) as Partial<typeof preferences>;
      for (const k of ['defaultLicense', 'crosspostInaturalist', 'crosspostInaturalistRequirePhotos', 'scientificNameFirst'] as const) {
        if (k in body) (preferences as Record<string, unknown>)[k] = body[k] ?? null;
      }
    }
    return Response.json(preferences, { headers: CORS });
  },
  '/api/inat/account': (req) => {
    if (!signedIn(req)) return unauthorized();
    if (req.method === 'DELETE') inatLogin = null;
    return Response.json({ enabled: true, login: inatLogin, linkedAt: inatLogin ? new Date().toISOString() : null }, { headers: CORS });
  },
  // Its authorize page stands in for iNaturalist's: it approves at once, as the
  // appview's callback then hands an app's link back to the app.
  '/api/inat/authorize': (req) => {
    if (!signedIn(req)) return unauthorized();
    const redirect = new URL(req.url).searchParams.get('redirect_uri') ?? '';
    if (!allowedRedirect(redirect)) return Response.json({ error: 'This app isn’t allowed to link an account here' }, { status: 400, headers: CORS });
    const state = random();
    inatLinks.set(state, redirect);
    return Response.json({ url: `http://127.0.0.1:8787/__inat/authorize?client_id=fixture&state=${state}` }, { headers: CORS });
  },
  '/__inat/authorize': (req) => {
    const state = new URL(req.url).searchParams.get('state') ?? '';
    const redirect = inatLinks.get(state);
    if (!redirect) return new Response('Unknown state', { status: 400 });
    const back = new URL(redirect);
    back.searchParams.set('code', `inat-${state}`);
    back.searchParams.set('state', state);
    return Response.redirect(back.toString(), 303);
  },
  '/api/inat/link': async (req) => {
    if (!signedIn(req)) return unauthorized();
    const { code, state } = (await req.json()) as { code: string; state: string };
    if (!inatLinks.has(state) || code !== `inat-${state}`) return Response.json({ error: 'Unknown or expired authorization' }, { status: 400, headers: CORS });
    inatLinks.delete(state);
    inatLogin = 'naturalist_on_inat';
    return Response.json({ enabled: true, login: inatLogin, linkedAt: new Date().toISOString() }, { headers: CORS });
  },
  '/api/inat/crosspost': async (req) => {
    if (!signedIn(req)) return unauthorized();
    const { uri } = (await req.json()) as { uri: string };
    if (!inatLogin) return Response.json({ error: 'Link an iNaturalist account first' }, { status: 409, headers: CORS });
    crossposts.set(uri, { status: 'pending', inatUrl: null });
    return Response.json({ status: 'pending', lastError: null, inatUrl: null }, { status: 202, headers: CORS });
  },
  // A pending cross-post is synced by the next time anyone asks.
  '/api/inat/crosspost/*': (req) => {
    if (!signedIn(req)) return unauthorized();
    const uri = decodeURIComponent(new URL(req.url).pathname.slice('/api/inat/crosspost/'.length));
    const c = crossposts.get(uri);
    if (c?.status === 'pending') crossposts.set(uri, { status: 'synced', inatUrl: 'https://www.inaturalist.org/observations/1' });
    return Response.json({ status: c?.status ?? null, lastError: null, inatUrl: c?.inatUrl ?? null }, { headers: CORS });
  },
  // The home feed needs a session; its rows stand in from Explore's first recorded
  // page, after what this person made here, newest first, as the appview lists them.
  '/api/feeds/home': (req) => {
    if (!signedIn(req)) return Response.json({ error: 'Not signed in' }, { status: 401, headers: CORS });
    const page = RECORDED['/api/feeds/explore?limit=20'] as { occurrences: unknown[] };
    const made = [...createdOnes].reverse().map(([uri, r]) => createdDetail(uri, r).occurrence);
    return Response.json({ ...page, occurrences: [...made, ...page.occurrences] }, { headers: CORS });
  },
  '/api/*': (req) => {
    const key = fixtureKey(new URL(req.url));
    // A taxon search nothing was recorded for finds nothing, as the appview's does.
    if (!(key in RECORDED) && key.startsWith('/api/taxa/search?')) return Response.json({ results: [] }, { headers: CORS });
    if (!(key in RECORDED)) {
      console.error(`server.ts: no fixture for ${key}; add it to record.ts`);
      return Response.json({ error: `No fixture for ${key}` }, { status: 404, headers: CORS });
    }
    return Response.json(RECORDED[key], { headers: CORS });
  },
  '/media/blob/:did/:cid': (req) => placeholder(req.params.cid),
  '/media/thumb/:did/:cid': (req) => placeholder(req.params.cid),
};

const live = { '/api/*': proxy, '/media/*': proxy, '/oauth/*': proxy };

// A route answers every method, so each answers the preflight a request with
// the session's Authorization header sends first.
type Handler = (req: any) => Response | Promise<Response>;
const preflighted = (routes: Record<string, Handler>) => Object.fromEntries(
  Object.entries(routes).map(([path, handle]) => [path, (req: Request) =>
    req.method === 'OPTIONS' ? new Response(null, { status: 204, headers: CORS }) : handle(req)]),
);

Bun.serve({
  hostname,
  port: Number(port),
  routes: {
    '/health': () => new Response('ok'),
    ...preflighted(UPSTREAM ? live : fixtures),
  },
});
console.log(`server.ts: ${API} → ${UPSTREAM ?? 'fixtures/'}`);
