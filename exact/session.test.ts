// Who is signed in, when that changes while the appview is being asked: `bun test session.test.ts`.
import { afterEach, describe, expect, test } from 'bun:test';
import type { Storage, Store } from './app.contract.d.ts';
import { answer } from './app.ts';

const SESSION = 'observing.session';
const A = { token: 'token-a', did: 'did:plc:a' };
const B = { token: 'token-b', did: 'did:plc:b' };
const USERS: Record<string, { did: string; handle: string; displayName: string }> = {
  'token-a': { did: A.did, handle: 'a.test', displayName: 'Person A' },
  'token-b': { did: B.did, handle: 'b.test', displayName: 'Person B' },
};
const realFetch = globalThis.fetch;
afterEach(() => {
  globalThis.fetch = realFetch;
});

/** Ask who is signed in as A, make `change` while A's /oauth/me is in flight, then answer it with `reply`. */
async function askAsA(change: (store: Store) => void, reply: () => Response) {
  const secrets = new Map([[SESSION, JSON.stringify(A)]]);
  const store = {
    get: (name: string) => secrets.get(name) ?? null,
    set: (name: string, value: string) => void secrets.set(name, value),
    forget: (name: string) => void secrets.delete(name),
  } as unknown as Store;
  const inFlight = Promise.withResolvers<void>();
  globalThis.fetch = (async (_url: string, init: { headers: Record<string, string> }) => {
    const token = init.headers.Authorization?.replace('Bearer ', '') ?? '';
    if (token !== A.token) return Response.json({ user: USERS[token] ?? null });
    await inFlight.promise;
    return reply();
  }) as unknown as typeof fetch;
  const asked = answer('session', [], store, {} as Storage, {} as never);
  change(store);
  inFlight.resolve();
  const account = await asked;
  const saved = secrets.get(SESSION);
  return { account, saved: saved ? JSON.parse(saved) : null };
}

const nothing = () => undefined;
const signOut = (store: Store) => store.forget(SESSION);
const switchToB = (store: Store) => store.set(SESSION, JSON.stringify(B));
const isA = () => Response.json({ user: USERS[A.token] });
const ended = () => Response.json({ user: null });
const unreachable = (): Response => {
  throw new TypeError('offline');
};
const refused = () => new Response('', { status: 401 });

describe('session', () => {
  test('with nothing changed, an answer is saved and an ended session forgotten', async () => {
    const known = await askAsA(nothing, isA);
    expect(known.account).toMatchObject({ signedIn: true, did: A.did, handle: '@a.test' });
    expect(known.saved).toMatchObject({ ...A, handle: 'a.test', name: 'Person A' });
    const over = await askAsA(nothing, ended);
    expect(over.account).toMatchObject({ signedIn: false, error: 'Your session ended. Sign in again.' });
    expect(over.saved).toBeNull();
  });

  for (const [what, reply] of Object.entries({ isA, ended, unreachable, refused })) {
    test(`signing out during the request stands (${what})`, async () => {
      const { account, saved } = await askAsA(signOut, reply);
      expect(saved).toBeNull();
      expect(account).toMatchObject({ signedIn: false, did: '', error: '' });
    });

    test(`switching account during the request stands (${what})`, async () => {
      const { account, saved } = await askAsA(switchToB, reply);
      expect(saved).toMatchObject({ ...B, handle: 'b.test', name: 'Person B' });
      expect(account).toMatchObject({ signedIn: true, did: B.did, handle: '@b.test', name: 'Person B' });
    });
  }
});
