import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs/promises';
import os from 'node:os';
import path from 'node:path';
import { createSyncServer } from './server.mjs';

async function startServer(opts = {}) {
  const dataDir = opts.dataDir || (await fs.mkdtemp(path.join(os.tmpdir(), 'wanflow-sync-test-')));
  const server = createSyncServer({ dataDir, token: opts.token || '' });
  await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
  const { port } = server.address();
  return {
    dataDir,
    base: `http://127.0.0.1:${port}`,
    close: () => new Promise((resolve) => server.close(resolve)),
  };
}

const manifest = (ws) => ({
  format: 'wanflow-sync',
  version: 1,
  workspaceId: ws,
  name: '家',
  createdAt: 1,
  createdBy: '爸爸',
});

const doc = (ws, uid, ops = []) => ({
  format: 'wanflow-sync',
  version: 1,
  workspaceId: ws,
  device: uid,
  actor: '爸爸',
  deviceName: 'Mac',
  platform: 'macos',
  updatedAt: 1,
  ops,
});

test('manifest and device documents round-trip with listing', async () => {
  const s = await startServer();
  try {
    let r = await fetch(`${s.base}/healthz`);
    assert.equal(r.status, 200);

    r = await fetch(`${s.base}/v1/workspaces/ws-home/manifest`);
    assert.equal(r.status, 404);

    r = await fetch(`${s.base}/v1/workspaces/ws-home/manifest`, {
      method: 'PUT',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify(manifest('ws-home')),
    });
    assert.equal(r.status, 200);

    r = await fetch(`${s.base}/v1/workspaces/ws-home/manifest`);
    assert.equal(r.status, 200);
    assert.deepEqual(await r.json(), manifest('ws-home'));

    r = await fetch(`${s.base}/v1/workspaces/ws-home/devices`);
    assert.deepEqual(await r.json(), { devices: [] });

    const d = doc('ws-home', 'dev-a', [{ id: 'op-1', device: 'dev-a', ts: 1, kind: 'decision', subject: 'asset:h1', payload: { value: 'keep' } }]);
    r = await fetch(`${s.base}/v1/workspaces/ws-home/devices/dev-a`, {
      method: 'PUT',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify(d),
    });
    assert.equal(r.status, 200);

    r = await fetch(`${s.base}/v1/workspaces/ws-home/devices`);
    assert.deepEqual(await r.json(), { devices: ['dev-a'] });

    r = await fetch(`${s.base}/v1/workspaces/ws-home/devices/dev-a`);
    assert.equal(r.status, 200);
    assert.deepEqual(await r.json(), d);

    r = await fetch(`${s.base}/v1/workspaces/ws-home/devices/dev-missing`);
    assert.equal(r.status, 404);
  } finally {
    await s.close();
  }
});

test('token auth is enforced when configured', async () => {
  const s = await startServer({ token: 'secret-token' });
  try {
    let r = await fetch(`${s.base}/healthz`);
    assert.equal(r.status, 200);
    r = await fetch(`${s.base}/v1/workspaces/ws-x/manifest`, {
      method: 'PUT',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify(manifest('ws-x')),
    });
    assert.equal(r.status, 401);
    r = await fetch(`${s.base}/v1/workspaces/ws-x/manifest`, {
      method: 'PUT',
      headers: { 'content-type': 'application/json', authorization: 'Bearer wrong' },
      body: JSON.stringify(manifest('ws-x')),
    });
    assert.equal(r.status, 401);
    r = await fetch(`${s.base}/v1/workspaces/ws-x/manifest`, {
      method: 'PUT',
      headers: { 'content-type': 'application/json', authorization: 'Bearer secret-token' },
      body: JSON.stringify(manifest('ws-x')),
    });
    assert.equal(r.status, 200);
    r = await fetch(`${s.base}/v1/workspaces/ws-x/manifest`, {
      headers: { authorization: 'Bearer secret-token' },
    });
    assert.equal(r.status, 200);
  } finally {
    await s.close();
  }
});

test('invalid ids, mismatched documents and bad methods are rejected', async () => {
  const s = await startServer();
  try {
    let r = await fetch(`${s.base}/v1/workspaces/..%2Fescape/devices`);
    assert.equal(r.status, 400);
    r = await fetch(`${s.base}/v1/workspaces/ws-a/manifest`, {
      method: 'PUT',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify(manifest('ws-b')),
    });
    assert.equal(r.status, 400);
    r = await fetch(`${s.base}/v1/workspaces/ws-a/devices/..%2Fmanifest`, {
      method: 'PUT',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({}),
    });
    assert.equal(r.status, 400);
    r = await fetch(`${s.base}/v1/workspaces/ws-a/devices/dev-a`, {
      method: 'PUT',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify(doc('ws-a', 'dev-b')),
    });
    assert.equal(r.status, 400);
    r = await fetch(`${s.base}/v1/workspaces/ws-a/devices`, { method: 'PUT' });
    assert.equal(r.status, 405);
    r = await fetch(`${s.base}/nope`);
    assert.equal(r.status, 404);
  } finally {
    await s.close();
  }
});
