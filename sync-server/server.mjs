#!/usr/bin/env node
// WanFlow 云端同步中转：零依赖 Node 服务，自托管在家庭服务器 / 云主机 / NAS 容器里。
// 只保存「工程文件」操作日志（取舍/星级/时间/标签/精选集/项目），不接收原图。
// 每个设备只读写自己的日志文件，服务端不做业务合并，合并由客户端确定性完成。

import http from 'node:http';
import fs from 'node:fs/promises';
import path from 'node:path';
import crypto from 'node:crypto';
import { fileURLToPath } from 'node:url';

const ID_RE = /^[A-Za-z0-9._-]{1,128}$/;
const FORMAT = 'wanflow-sync';
const MAX_BODY_BYTES = 20 * 1024 * 1024;

function validId(value) {
  return typeof value === 'string' && ID_RE.test(value) && value !== '.' && value !== '..';
}

function tokenEquals(given, expected) {
  const a = Buffer.from(String(given || ''));
  const b = Buffer.from(String(expected || ''));
  if (a.length !== b.length) return false;
  return crypto.timingSafeEqual(a, b);
}

async function readBody(req, limit) {
  return new Promise((resolve, reject) => {
    const chunks = [];
    let total = 0;
    req.on('data', (chunk) => {
      total += chunk.length;
      if (total > limit) {
        reject(Object.assign(new Error('请求体过大'), { status: 413 }));
        req.destroy();
        return;
      }
      chunks.push(chunk);
    });
    req.on('end', () => resolve(Buffer.concat(chunks)));
    req.on('error', reject);
  });
}

async function readJsonFile(file) {
  try {
    const raw = await fs.readFile(file, 'utf8');
    return JSON.parse(raw);
  } catch (err) {
    if (err && err.code === 'ENOENT') return null;
    throw err;
  }
}

async function writeJsonAtomic(file, value) {
  await fs.mkdir(path.dirname(file), { recursive: true });
  const tmp = `${file}.tmp-${process.pid}-${crypto.randomBytes(6).toString('hex')}`;
  await fs.writeFile(tmp, JSON.stringify(value), 'utf8');
  await fs.rename(tmp, file);
}

function sendJson(res, status, body) {
  const data = Buffer.from(JSON.stringify(body));
  res.writeHead(status, {
    'content-type': 'application/json; charset=utf-8',
    'content-length': data.length,
    'cache-control': 'no-store',
  });
  res.end(data);
}

export function createSyncServer({ dataDir, token = '', maxBodyBytes = MAX_BODY_BYTES } = {}) {
  if (!dataDir) throw new Error('dataDir is required');
  const root = path.resolve(dataDir);
  const workspacesDir = path.join(root, 'workspaces');

  const workspaceDir = (ws) => path.join(workspacesDir, ws);
  const manifestFile = (ws) => path.join(workspaceDir(ws), 'manifest.json');
  const devicesDir = (ws) => path.join(workspaceDir(ws), 'devices');
  const deviceFile = (ws, uid) => path.join(devicesDir(ws), `${uid}.json`);

  function authorized(req) {
    if (!token) return true;
    const h = req.headers.authorization || '';
    if (!h.startsWith('Bearer ')) return false;
    return tokenEquals(h.slice('Bearer '.length), token);
  }

  async function handle(req, res) {
    const url = new URL(req.url || '/', 'http://localhost');
    if (req.method === 'GET' && url.pathname === '/healthz') {
      return sendJson(res, 200, { ok: true, service: 'wanflow-sync', version: 1 });
    }
    if (!url.pathname.startsWith('/v1/')) {
      return sendJson(res, 404, { error: 'not found' });
    }
    if (!authorized(req)) {
      return sendJson(res, 401, { error: 'unauthorized' });
    }
    let segs;
    try {
      segs = url.pathname.split('/').filter(Boolean).map(decodeURIComponent);
    } catch {
      return sendJson(res, 400, { error: 'bad path' });
    }
    if (segs.length < 4 || segs[0] !== 'v1' || segs[1] !== 'workspaces') {
      return sendJson(res, 404, { error: 'not found' });
    }
    const ws = segs[2];
    if (!validId(ws)) return sendJson(res, 400, { error: 'invalid workspace id' });
    const rest = segs.slice(3);

    // /v1/workspaces/:ws/manifest
    if (rest.length === 1 && rest[0] === 'manifest') {
      if (req.method === 'GET') {
        const manifest = await readJsonFile(manifestFile(ws));
        if (!manifest) return sendJson(res, 404, { error: 'workspace not found' });
        return sendJson(res, 200, manifest);
      }
      if (req.method === 'PUT') {
        const raw = await readBody(req, maxBodyBytes);
        let manifest;
        try {
          manifest = JSON.parse(raw.toString('utf8'));
        } catch {
          return sendJson(res, 400, { error: 'invalid json' });
        }
        if (
          !manifest ||
          typeof manifest !== 'object' ||
          manifest.format !== FORMAT ||
          typeof manifest.version !== 'number' ||
          manifest.workspaceId !== ws
        ) {
          return sendJson(res, 400, { error: 'invalid manifest' });
        }
        await writeJsonAtomic(manifestFile(ws), manifest);
        return sendJson(res, 200, { ok: true });
      }
      return sendJson(res, 405, { error: 'method not allowed' });
    }

    // /v1/workspaces/:ws/devices
    if (rest.length === 1 && rest[0] === 'devices') {
      if (req.method !== 'GET') return sendJson(res, 405, { error: 'method not allowed' });
      let entries = [];
      try {
        entries = await fs.readdir(devicesDir(ws));
      } catch (err) {
        if (!err || err.code !== 'ENOENT') throw err;
      }
      const devices = entries
        .filter((name) => name.endsWith('.json'))
        .map((name) => name.slice(0, -'.json'.length))
        .filter(validId)
        .sort();
      return sendJson(res, 200, { devices });
    }

    // /v1/workspaces/:ws/devices/:uid
    if (rest.length === 2 && rest[0] === 'devices') {
      const uid = rest[1];
      if (!validId(uid)) return sendJson(res, 400, { error: 'invalid device id' });
      if (req.method === 'GET') {
        const doc = await readJsonFile(deviceFile(ws, uid));
        if (!doc) return sendJson(res, 404, { error: 'device doc not found' });
        return sendJson(res, 200, doc);
      }
      if (req.method === 'PUT') {
        const raw = await readBody(req, maxBodyBytes);
        let doc;
        try {
          doc = JSON.parse(raw.toString('utf8'));
        } catch {
          return sendJson(res, 400, { error: 'invalid json' });
        }
        if (
          !doc ||
          typeof doc !== 'object' ||
          doc.format !== FORMAT ||
          typeof doc.version !== 'number' ||
          doc.device !== uid ||
          (doc.workspaceId && doc.workspaceId !== ws)
        ) {
          return sendJson(res, 400, { error: 'invalid device doc' });
        }
        await writeJsonAtomic(deviceFile(ws, uid), doc);
        return sendJson(res, 200, { ok: true });
      }
      return sendJson(res, 405, { error: 'method not allowed' });
    }

    return sendJson(res, 404, { error: 'not found' });
  }

  const server = http.createServer((req, res) => {
    handle(req, res).catch((err) => {
      const status = err && Number.isInteger(err.status) ? err.status : 500;
      if (status >= 500) console.error('[wanflow-sync]', err);
      if (!res.headersSent) sendJson(res, status, { error: err?.message || 'internal error' });
      else res.end();
    });
  });
  return server;
}

function isEntry() {
  if (!process.argv[1]) return false;
  try {
    return path.resolve(process.argv[1]) === fileURLToPath(import.meta.url);
  } catch {
    return false;
  }
}

if (isEntry()) {
  const port = Number(process.env.PORT || 8787);
  const host = process.env.HOST || '0.0.0.0';
  const dataDir = process.env.DATA_DIR || path.resolve('sync-data');
  const token = process.env.WANFLOW_SYNC_TOKEN || '';
  if (!token) {
    console.warn('[wanflow-sync] 未设置 WANFLOW_SYNC_TOKEN，服务处于无鉴权模式；公网部署请务必设置令牌。');
  }
  const server = createSyncServer({ dataDir, token });
  server.listen(port, host, () => {
    console.log(`[wanflow-sync] listening on http://${host}:${port}, data=${dataDir}`);
  });
  const shutdown = () => server.close(() => process.exit(0));
  process.on('SIGINT', shutdown);
  process.on('SIGTERM', shutdown);
}
