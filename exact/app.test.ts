// Unit tests for app.ts: what a source does that the Contract tests can't see,
// as Exact's recipe has them (.exact/checkout/docs/recipes/unit-tests.md).
import { afterEach, expect, test } from 'bun:test';
import type { Storage, Store } from './app.contract.d.ts';

const { answer, API } = await import('./app.ts');

const realFetch = globalThis.fetch;
afterEach(() => {
  globalThis.fetch = realFetch;
});

const store = {
  get: (key: string) => (key === 'observing.session' ? JSON.stringify({ token: 't', did: 'did:plc:me' }) : null),
} as unknown as Store;

// App files in memory, with each write's size.
function fakeStorage(photo: Uint8Array) {
  const files = new Map<string, Uint8Array[]>();
  const writes: number[] = [];
  const storage = {
    fs: {
      mkdir: async () => {},
      readFile: async () => photo.slice().buffer,
      compressImage: async (_from: string, to: string) => ({ path: to }),
      appendFile: async (path: string, data: Uint8Array) => {
        writes.push(data.length);
        files.set(path, [...(files.get(path) ?? []), data]);
      },
      rm: async (path: string) => void files.delete(path),
    },
  } as unknown as Storage;
  const read = (path: string) => Buffer.concat(files.get(path) ?? []).toString();
  return { storage, files, writes, read };
}

test('a new observation sends its photos from a file written in small pieces', async () => {
  // Bigger than one piece, and not a multiple of 3, so the last piece pads.
  const photo = crypto.getRandomValues(new Uint8Array(100_001));
  photo.set([0xff, 0xd8]);
  const { storage, files, writes, read } = fakeStorage(photo);
  let sent: { images: { data: string; mimeType: string }[]; latitude: number } | null = null;
  let inline: unknown = 'not sent';
  globalThis.fetch = (async (url: unknown, init?: RequestInit & { exactBodyFrom?: string }) => {
    const path = String(url).slice(API.length);
    if (path === '/api/user/upload-limit') return Response.json({ maxImageBytes: 1_000_000 });
    if (path === '/api/occurrences' && init?.method === 'POST') {
      inline = init.body;
      sent = JSON.parse(read(init.exactBodyFrom!));
      return Response.json({ uri: 'at://did:plc:me/bio.lexicons.temp.v0-1.occurrence/abc' });
    }
    return Response.json({ occurrence: {}, identifications: [], comments: [] });
  }) as typeof fetch;

  const args = [['app:/tmp/picked/a.jpg'], '', '', '', '', '', '', 37.77, -122.28, 0, '', '', [], '', '', false];
  const result = await answer('createObservation', args as never, store, storage);

  expect(result).toMatchObject({ ok: true, rkey: 'abc' });
  expect(inline).toBeUndefined();
  expect(sent!.latitude).toBe(37.77);
  expect(sent!.images).toEqual([{ mimeType: 'image/jpeg', data: Buffer.from(photo).toString('base64') }]);
  // Each piece is a small turn's work on a phone, not the whole photo.
  expect(writes.length).toBeGreaterThan(3);
  expect(Math.max(...writes)).toBeLessThan(40_000);
  // The body file is gone once it's sent.
  expect(files.size).toBe(0);
});
