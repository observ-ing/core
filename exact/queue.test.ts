// The upload queue against an in-memory app:/ filesystem: `bun test queue.test.ts`.
import { describe, expect, test } from 'bun:test';
import type { Storage } from './app.contract.d.ts';
import { enqueue, readQueue, sendWaiting } from './queue.ts';

function memoryStorage() {
  const files = new Map<string, Uint8Array>();
  const missing = (path: string) => Object.assign(new Error(`${path}: no such file`), { code: 'ENOENT' });
  const fs = {
    readFile: async (path: string) => {
      const bytes = files.get(path);
      if (!bytes) throw missing(path);
      return bytes;
    },
    atomicWriteFile: async (path: string, bytes: Uint8Array) => {
      files.set(path, bytes);
    },
    mkdir: async () => undefined,
    rm: async (path: string) => {
      files.delete(path);
    },
  };
  return { files, storage: { fs } as unknown as Storage };
}

const draft = (title: string) => ({
  title,
  thumb: '',
  body: { latitude: 1, longitude: 2, scientificName: title },
  jpegs: [new Uint8Array([0xff, 0xd8, 0xff])],
});
const created = (uri: string) => Response.json({ uri, cid: 'c' });
const toBase64 = (b: Uint8Array) => btoa(String.fromCharCode(...b));

describe('sendWaiting', () => {
  test('each one sent leaves the queue file before the next is tried', async () => {
    const { storage } = memoryStorage();
    await enqueue(storage, [draft('A'), draft('B')]);
    const seenAtSecond: string[] = [];
    let n = 0;
    const result = await sendWaiting(storage, async (body) => {
      n += 1;
      // What a relaunch now would find: A has gone once its POST answered.
      if (n === 2) seenAtSecond.push(...(await readQueue(storage)).map((q) => q.title));
      if (n === 2) throw new TypeError('offline');
      return created(`at://did:plc:me/occ/${body.scientificName}`);
    }, toBase64);
    expect(seenAtSecond).toEqual(['B']);
    expect(result.sent).toBe(1);
    expect(result.offline).toBe(true);
    expect((await readQueue(storage)).map((q) => [q.title, q.status])).toEqual([['B', 'waiting']]);
  });

  test('an item whose photos are gone fails on its own and the rest still go', async () => {
    const { files, storage } = memoryStorage();
    await enqueue(storage, [draft('A'), draft('B')]);
    const [a] = await readQueue(storage);
    for (const p of a!.photos) files.delete(p);
    const posted: string[] = [];
    const result = await sendWaiting(storage, async (body) => {
      posted.push(String(body.scientificName));
      return created(`at://did:plc:me/occ/${body.scientificName}`);
    }, toBase64);
    expect(posted).toEqual(['B']);
    expect(result).toMatchObject({ sent: 1, failed: 1, waiting: 0, offline: false });
    const left = await readQueue(storage);
    expect(left.map((q) => [q.title, q.status, q.error])).toEqual([['A', 'failed', 'Its photos are no longer on this device.']]);
  });

  test('an item whose photos can’t be read just now waits, the rest still go, and a later run sends it', async () => {
    const { storage } = memoryStorage();
    await enqueue(storage, [draft('A'), draft('B')]);
    const [a] = await readQueue(storage);
    const { readFile } = storage.fs;
    const posted: string[] = [];
    const post = async (body: { scientificName?: string | null }) => {
      posted.push(String(body.scientificName));
      return created(`at://did:plc:me/occ/${body.scientificName}`);
    };
    for (const code of ['EACCES', 'EBUSY', 'failed']) {
      storage.fs.readFile = (async (path: string) => {
        if (a!.photos.includes(path)) throw Object.assign(new Error(`${path}: ${code}`), { code });
        return readFile(path);
      }) as typeof readFile;
      expect(await sendWaiting(storage, post, toBase64)).toMatchObject({ failed: 0, waiting: 1, offline: false });
      expect((await readQueue(storage)).map((q) => [q.title, q.status, q.error])).toEqual([['A', 'waiting', '']]);
    }
    expect(posted).toEqual(['B']);
    storage.fs.readFile = readFile;
    expect(await sendWaiting(storage, post, toBase64)).toMatchObject({ sent: 1, failed: 0, waiting: 0 });
    expect(posted).toEqual(['B', 'A']);
  });

  test('a lapsed session stops the run and keeps what is waiting', async () => {
    const { storage } = memoryStorage();
    await enqueue(storage, [draft('A'), draft('B')]);
    let calls = 0;
    const result = await sendWaiting(storage, async () => {
      calls += 1;
      return Response.json({ error: 'Not signed in' }, { status: 401 });
    }, toBase64);
    expect(calls).toBe(1);
    expect(result).toMatchObject({ sent: 0, waiting: 2, error: 'Your session ended. Sign in again to upload.' });
  });

  test('a refusal marks that one failed and goes on; a server error keeps it waiting', async () => {
    const { storage } = memoryStorage();
    await enqueue(storage, [draft('A'), draft('B'), draft('C')]);
    const result = await sendWaiting(storage, async (body) => {
      if (body.scientificName === 'A') return Response.json({ error: 'Bad date' }, { status: 400 });
      if (body.scientificName === 'B') return new Response('', { status: 503 });
      return created('at://did:plc:me/occ/C');
    }, toBase64);
    expect(result).toMatchObject({ sent: 1, failed: 1, waiting: 1 });
    expect((await readQueue(storage)).map((q) => [q.title, q.status, q.error])).toEqual([
      ['A', 'failed', 'Bad date'],
      ['B', 'waiting', ''],
    ]);
  });
});
