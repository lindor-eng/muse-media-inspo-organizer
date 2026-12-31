// Two engines side by side, one 1.6.0's and one Rust, each met by the same other computers, which
// misbehave in every way that has an answer. What the two say has to be the same.
import crypto from 'node:crypto';
import { EventEmitter } from 'node:events';
import fs from 'node:fs';
import http from 'node:http';
import type net from 'node:net';
import path from 'node:path';
import Database from 'better-sqlite3';
import * as sqliteVec from 'sqlite-vec';
import { runMigrations } from '../../../src/main/database/schema';
import { commitment, deriveKeys, newPairKeys, open, pairingCode, pairingWrapKey, responseKey, seal, sealStream, sharedSecret, signRequest } from '../../../src/main/sync/crypto';
import type { Discovery, FoundPeer } from '../../../src/main/sync/discovery';
import type { SyncState } from '../../../src/shared/sync-state';
import { makeEngine } from './sync';

const root = process.env.MUSE_WORK!;
const groupKey = crypto.createHash('sha256').update('a group').digest();
const keys = deriveKeys(groupKey);
const ownId = 'a'.repeat(32), friend = 'b'.repeat(32), stranger = 'c'.repeat(32), other = 'd'.repeat(32);
const pause = (ms: number) => new Promise((done) => setTimeout(done, ms));
const hash = (what: string) => crypto.createHash('sha256').update(what).digest('hex');
const bytes = crypto.createHash('sha512').update('file').digest();

class Quiet extends EventEmitter implements Discovery { advertise(): void {} stop(): void {} }

/** A library, and `sync.json` as given. */
function made(kind: string, what: string, config: object | null) {
  const dir = path.join(root, `${what}-${kind}`);
  for (const d of ['originals', 'thumbnails']) fs.mkdirSync(path.join(dir, 'library', d), { recursive: true });
  const db = new Database(path.join(dir, 'library', 'library.db'));
  db.pragma('journal_mode = WAL'); db.pragma('foreign_keys = ON');
  sqliteVec.load(db); runMigrations(db);
  db.prepare("UPDATE settings SET value = ? WHERE key = 'sync_device_id'").run(ownId);
  db.prepare("UPDATE settings SET value = ? WHERE key = 'sync_epoch'").run('e'.repeat(32));
  db.exec('DELETE FROM sync_rows');
  for (const name of ['One', 'Two', 'Three']) db.prepare('INSERT INTO folders (id, name) VALUES (?, ?)').run(name, name);
  db.exec(`UPDATE sync_rows SET version = 1000 + seq, origin = '${ownId}'`);
  if (config) fs.writeFileSync(path.join(dir, 'sync.json'), JSON.stringify(config));
  const logs: string[] = [];
  const engine = makeEngine({
    db, libraryPath: path.join(dir, 'library'), configFile: path.join(dir, 'sync.json'), host: '127.0.0.1',
    sealer: { seal: (b) => `test:${b.toString('base64')}`, open: (s) => { if (!s.startsWith('test:')) throw new Error('not ours'); return Buffer.from(s.slice(5), 'base64'); } },
    defaultName: () => kind, createDiscovery: () => new Quiet(), log: (m) => logs.push(m),
  });
  let state = {} as SyncState;
  const summaries: unknown[] = [];
  engine.on('state', (s: SyncState) => { state = s; });
  engine.on('synced', (s) => summaries.push(s));
  return { kind, dir, db, engine, logs, summaries, state: () => state };
}
type Made = ReturnType<typeof made>;

/** Without what's different for good reason. */
function plain(value: unknown, kind: string): unknown {
  return JSON.parse(JSON.stringify(value, (key, v) => (key === 'lastSyncedAt' && v ? 'a time' : key === 'version' ? 'version' : v)).replaceAll(kind, 'NAME'));
}

let failures = 0;
async function same(what: string, config: object | null, doing: (m: Made) => Promise<unknown>): Promise<void> {
  try {
    const ends = await Promise.all(['Old', 'Rusty'].map(async (kind) => {
      const m = made(kind, what.replace(/\W+/g, '-'), config);
      await m.engine.start();
      const end = await doing(m);
      await m.engine.stop();
      return plain(end, kind);
    }));
    const [a, b] = ends.map((e) => JSON.stringify(e));
    const [x, y] = ends as [Record<string, unknown>, Record<string, unknown>];
    console.log(`${a === b ? '✓' : '✗'} ${what}`);
    if (process.env.VERBOSE) console.log(`    ${a}`);
    if (a !== b) {
      failures += 1;
      for (const k of new Set([...Object.keys(x), ...Object.keys(y)])) if (JSON.stringify(x[k]) !== JSON.stringify(y[k])) console.log(`    ${k}: 1.6.0 ${JSON.stringify(x[k])}\n    ${' '.repeat(k.length)}  Rust  ${JSON.stringify(y[k])}`);
    }
  } catch (err) { failures += 1; console.log(`✗ ${what}: ${String((err as Error).stack)}`); }
}

const paired = { enabled: true, name: '', group: { id: 'g', sealedKey: `test:${groupKey.toString('base64')}` }, peers: { [friend]: { name: 'Friend', lastSyncedAt: 5 } }, cursors: {} };
const alone = { enabled: true };

// MARK: - Being asked

async function raw(m: Made, method: string, target: string, headers: Record<string, string> = {}, body?: string | Buffer) {
  return new Promise<{ status: number; headers: http.IncomingHttpHeaders; body: Buffer }>((done, fail) => {
    const req = http.request({ host: '127.0.0.1', port: m.engine.listeningPort, method, path: target, headers, agent: false, timeout: 20_000 }, (res) => {
      const parts: Buffer[] = [];
      res.on('data', (d) => parts.push(d)); res.on('error', fail);
      res.on('end', () => done({ status: res.statusCode!, headers: res.headers, body: Buffer.concat(parts) }));
    });
    req.on('error', fail); req.end(body);
  });
}
const answer = async (...given: Parameters<typeof raw>) => { const r = await raw(...given); return [r.status, r.headers['content-type'], r.headers['x-muse-iv'] ? 'sealed' : r.body.toString()]; };
/** As a paired computer asks, and the answer opened. */
async function ask(m: Made, method: string, target: string, more: Record<string, string> = {}, device = friend) {
  const signed = signRequest(keys, method, target, device);
  const r = await raw(m, method, target, { ...signed, ...more });
  const iv = r.headers['x-muse-iv'] as string;
  if (!iv) return [r.status, r.body.toString()];
  const plain = open(responseKey(keys, signed['x-muse-nonce']), iv, r.body);
  return [r.status, r.headers['content-type'], target.startsWith('/v1/files') ? hash(plain.toString('base64')) : JSON.parse(plain.toString())];
}

async function whoAsks() {
  await same('requests from a computer that is not paired', alone, async (m) => {
    const out: Record<string, unknown> = {};
    for (const [method, target] of [['GET', '/v1/hello'], ['GET', '/v1/hello?x=1'], ['POST', '/v1/hello'], ['GET', '/'], ['GET', '/v1/changes'], ['GET', '/v1/pair/start'], ['POST', '/v1/poke']]) out[`${method} ${target}`] = await answer(m, method, target);
    return out;
  });
  await same('requests from a paired computer', paired, async (m) => {
    const lib = path.join(m.dir, 'library');
    const name = `${hash('x')}.png`;
    fs.writeFileSync(path.join(lib, 'originals', name), bytes); fs.writeFileSync(path.join(lib, 'thumbnails', `${hash('empty')}.webp`), '');
    const out: Record<string, unknown> = {};
    const refs = (r: unknown) => `/v1/rows?refs=${encodeURIComponent(typeof r === 'string' ? r : JSON.stringify(r))}`;
    for (const target of ['/v1/changes', '/v1/changes?since=0&limit=2', '/v1/changes?since=1&limit=1', '/v1/changes?since=99', '/v1/changes?since=-4&limit=-4', '/v1/changes?since=x&limit=x', '/v1/changes?limit=0', '/v1/changes?limit=99999',
      '/v1/pending?since=0', '/v1/pending', '/v1/rows', refs([]), refs([{ tbl: 'folders', key: 'One' }, { tbl: 'folders', key: 'Nobody' }, { tbl: 'settings', key: 'x' }]), refs('{nonsense'),
      `/v1/files/originals/${name}`, `/v1/files/thumbnails/${hash('empty')}.webp`, `/v1/files/thumbnails/${name}`, '/v1/files/originals/library.db', '/v1/files/originals/..%2Flibrary.db', '/v1/files/other/x', '/v1/files/originals/', '/v1/files/originals/a/b', '/v1/nothing']) out[target] = await ask(m, 'GET', target);
    out['POST /v1/changes'] = await ask(m, 'POST', '/v1/changes');
    out.poke = await ask(m, 'POST', '/v1/poke');
    return out;
  });
  await same('requests that are not signed right', paired, async (m) => {
    const target = '/v1/changes?since=0';
    const good = signRequest(keys, 'GET', target, friend);
    const out: Record<string, unknown> = { none: await answer(m, 'GET', target) };
    for (const [what, headers] of Object.entries({
      'no device': { ...good, 'x-muse-device': '' }, 'no signature': { ...good, 'x-muse-sig': '' }, 'short nonce': { ...good, 'x-muse-nonce': 'ab' }, 'another time': { ...good, 'x-muse-time': String(Number(good['x-muse-time']) + 1) },
      'old': { ...good, 'x-muse-time': '1000' }, 'no time': { ...good, 'x-muse-time': 'soon' }, 'another group': signRequest(deriveKeys(crypto.randomBytes(32)), 'GET', target, friend), 'another target': signRequest(keys, 'GET', '/v1/changes?since=1', friend), 'another method': signRequest(keys, 'POST', target, friend),
      good, again: good,
    })) out[what] = await answer(m, 'GET', target, headers as unknown as Record<string, string>);
    return out;
  });
  await same('where a paired computer says it is', paired, async (m) => {
    const out: Record<string, unknown> = {};
    for (const [what, device, more] of [['no port', friend, {}], ['a bad port', friend, { 'x-muse-port': '70000' }], ['not a port', friend, { 'x-muse-port': 'x' }], ['a port', friend, { 'x-muse-port': '9', 'x-muse-name': 'New%20name' }], ['someone new', stranger, { 'x-muse-port': '9', 'x-muse-name': encodeURIComponent('Zoë’s Mac 🖥') }], ['no name', other, { 'x-muse-port': '9' }], ['a broken name', 'e'.repeat(32), { 'x-muse-port': '9', 'x-muse-name': '%E0%A4%A' }]] as const) {
      await ask(m, 'GET', '/v1/pending', more, device);
      await pause(120);
      out[what] = [m.state().peers.map((p) => [p.deviceId, p.name, p.online]), JSON.parse(fs.readFileSync(path.join(m.dir, 'sync.json'), 'utf-8')).peers];
    }
    return out;
  });
}

async function askedToPair() {
  const post = (m: Made, step: string, body: unknown) => answer(m, 'POST', `/v1/pair/${step}`, { 'content-type': 'application/json' }, typeof body === 'string' ? body : JSON.stringify(body));
  const hide = (a: unknown) => JSON.parse(JSON.stringify(a).replace(/session\\":\\"[0-9a-f]{32}/g, 'session').replace(/pub\\":\\"[^"\\]+/g, 'pub').replace(/"\d{6}"/g, '"code"').replace(/"session":"[0-9a-f]{32}"/g, '"session":"s"'));
  const begin = async (m: Made, name: unknown = 'Asker') => {
    const mine = newPairKeys();
    const started = JSON.parse(String((await raw(m, 'POST', '/v1/pair/start', {}, JSON.stringify({ device: stranger, name, commit: commitment(mine.publicKey) }))).body));
    const theirs = Buffer.from(started.pub ?? '', 'base64');
    return { mine, started, theirs, session: started.session as string, reveal: { session: started.session, pub: mine.publicKey.toString('base64') } };
  };
  const steps = async (m: Made) => {
    const out: Record<string, unknown> = {};
    for (const [what, step, body] of [['not JSON', 'start', '{'], ['nothing', 'start', ''], ['no device', 'start', {}], ['bad commit', 'start', { device: stranger, commit: 'x' }], ['no session', 'finish', {}], ['another session', 'reveal', { session: 'x' }], ['unknown', 'dance', {}], ['large', 'start', { name: 'x'.repeat(15_000) }]] as const) out[what] = await post(m, step, body);
    let p = await begin(m, 'N'.repeat(59) + '🖥');
    out.started = hide(JSON.stringify(p.started));
    out.unseen = m.state().incomingPair ?? null;
    out.busy = await post(m, 'start', { device: other, commit: hash('') });
    out['finish too soon'] = await post(m, 'finish', { session: p.session });
    out['unknown step'] = await post(m, 'dance', { session: p.session });
    out['another key'] = await post(m, 'reveal', { session: p.session, pub: newPairKeys().publicKey.toString('base64') });
    out['ended by that'] = await post(m, 'reveal', p.reveal);
    p = await begin(m);
    out.reveal = await post(m, 'reveal', p.reveal);
    out['reveal twice'] = await post(m, 'reveal', p.reveal);
    await pause(120);
    const code = pairingCode(sharedSecret(p.mine, p.theirs), p.mine.publicKey, p.theirs);
    out.asking = [m.state().incomingPair?.code === code, hide(m.state().incomingPair)];
    out.cancel = await post(m, 'cancel', { session: p.session });
    await pause(120);
    out.cancelled = [m.state().incomingPair, await post(m, 'finish', { session: p.session })];
    p = await begin(m); await post(m, 'reveal', p.reveal);
    let finishing = post(m, 'finish', { session: p.session });
    await pause(200);
    await m.engine.respondToPair('another', true); await m.engine.respondToPair(p.session, false);
    out.denied = await finishing;
    p = await begin(m, null); await post(m, 'reveal', p.reveal);
    await m.engine.respondToPair(p.session, true);
    await pause(120);
    out.allowed = hide(m.state().incomingPair);
    const done = JSON.parse(String((await raw(m, 'POST', '/v1/pair/finish', {}, JSON.stringify({ session: p.session }))).body));
    const wrap = pairingWrapKey(sharedSecret(p.mine, p.theirs), p.mine.publicKey, p.theirs);
    const grant = JSON.parse(open(wrap, done.iv, Buffer.from(done.payload, 'base64')).toString());
    const config = JSON.parse(fs.readFileSync(path.join(m.dir, 'sync.json'), 'utf-8'));
    out.grant = [Object.keys(grant), grant.device, grant.name, grant.members, `test:${grant.groupKey}` === config.group.sealedKey, grant.groupId === config.group.id, Buffer.from(grant.groupKey, 'base64').length];
    out.config = config.peers;
    await pause(120);
    out.after = { ...m.state(), port: 0 };
    return out;
  };
  await same('every step of being asked to pair', alone, steps);
  await same('being asked by one more, when paired', paired, steps);
  await same('being asked while sync is turned off', alone, async (m) => {
    const p = await begin(m); await post(m, 'reveal', p.reveal);
    const finishing = post(m, 'finish', { session: p.session }).then(() => 'answered', () => 'cut off');
    await pause(150);
    await m.engine.setEnabled(false);
    await finishing; await pause(120);
    return { state: m.state(), port: m.engine.listeningPort };
  });
}

// MARK: - Asking

type Reply = (req: http.IncomingMessage, body: string, res: http.ServerResponse) => void | Promise<void>;
async function pretend(reply: Reply): Promise<http.Server & { port: number }> {
  const server = http.createServer(async (req, res) => { let body = ''; for await (const d of req) body += d; await reply(req, body, res); });
  await new Promise<void>((done) => server.listen(0, '127.0.0.1', done));
  return Object.assign(server, { port: (server.address() as net.AddressInfo).port });
}
const json = (res: http.ServerResponse, status: number, body: unknown) => { res.writeHead(status, { 'content-type': 'application/json' }); res.end(JSON.stringify(body)); };

async function asks() {
  const theirs = newPairKeys();
  const good = { session: 's', pub: theirs.publicKey.toString('base64'), device: stranger, name: 'Real name' };
  const kinds: Record<string, Reply> = {
    refuses: (_, __, res) => json(res, 403, { error: 'Sync is off on that Mac.' }),
    'fails without saying why': (_, __, res) => json(res, 500, {}),
    'answers with a page': (_, __, res) => { res.writeHead(404); res.end('<html>'); },
    'is another computer': (_, __, res) => json(res, 200, { ...good, device: other }),
    'hangs up': (req) => { req.socket.destroy(); },
    'takes too long': () => undefined,
    'ends at the reveal': (req, _, res) => (req.url!.endsWith('start') ? json(res, 200, good) : json(res, 400, { error: 'bad key' })),
    'does not allow it': (req, _, res) => (req.url!.endsWith('start') ? json(res, 200, good) : req.url!.endsWith('reveal') ? json(res, 200, { ok: true }) : json(res, 403, { error: "Real name didn't allow it." })),
  };
  await Promise.all(Object.entries(kinds).map(([what, reply]) => same(`asking one that ${what}`, alone, async (m) => {
    const server = await pretend(reply);
    await m.engine.addPeer({ deviceId: stranger, name: 'Nearby', tag: '', host: '127.0.0.1', port: server.port });
    await pause(120);
    const before = m.state().nearby;
    await m.engine.pair('nobody'); await m.engine.pair(stranger);
    await pause(120);
    const asked = m.state().outgoingPair;
    const code = asked?.code; if (asked) asked.code = code ? 'code' : null;
    await m.engine.confirmPair(); await pause(120);
    const end = m.state().outgoingPair; if (end?.code) end.code = 'code';
    await m.engine.cancelPair(); await pause(120);
    server.closeAllConnections(); server.close();
    return { before, asked, end, after: m.state().outgoingPair, paired: m.state().paired };
  })));
  await same('asking one that allows it, in a group with others', alone, async (m) => {
    let revealed = Buffer.alloc(0);
    const server = await pretend((req, body, res) => {
      if (req.url!.endsWith('start')) return json(res, 200, good);
      if (req.url!.endsWith('reveal')) { revealed = Buffer.from(JSON.parse(body).pub, 'base64'); return json(res, 200, { ok: true }); }
      if (req.url!.endsWith('finish')) {
        const wrap = pairingWrapKey(sharedSecret(theirs, revealed), revealed, theirs.publicKey);
        const grant = { groupId: 'g', groupKey: groupKey.toString('base64'), device: stranger, name: 'Granter', members: [{ deviceId: ownId, name: 'you' }, { deviceId: friend, name: 'Friend' }] };
        const sealed = seal(wrap, Buffer.from(JSON.stringify(grant)));
        return json(res, 200, { iv: sealed.iv, payload: sealed.body.toString('base64') });
      }
      return json(res, 500, {});
    });
    await m.engine.addPeer({ deviceId: stranger, name: 'Nearby', tag: '', host: '127.0.0.1', port: server.port });
    await m.engine.pair(stranger); await pause(120);
    const code = m.state().outgoingPair?.code === pairingCode(sharedSecret(theirs, revealed), revealed, theirs.publicKey);
    await m.engine.confirmPair(); await pause(150);
    const done = m.state().outgoingPair; if (done) done.code = null;
    const config = JSON.parse(fs.readFileSync(path.join(m.dir, 'sync.json'), 'utf-8'));
    // Kept by id, in no order that matters.
    config.peers = Object.fromEntries(Object.entries(config.peers).sort(([a], [b]) => (a < b ? -1 : 1)));
    await pause(2600);
    const after = m.state();
    server.closeAllConnections(); server.close();
    return { code, done, config, after };
  });
}

// MARK: - Pulling

const image = (key: string, data: Record<string, unknown>, version = 5000) => ({ tbl: 'images', key, version, origin: friend, deleted: false, data: {
  id: key, filename: `${key}.png`, title: key, notes: null, alt_text: null, source_url: null, rating: null, width: 1, height: 1, file_size: 1, file_type: 'png', hash: hash('h' + key), is_trashed: 0, trashed_at: null, folder_id: null,
  created_at: '2026-01-01 00:00:00', imported_at: '2026-01-01 00:00:00', file_created_at: null, file_modified_at: null, duration_ms: null, captions_version: null, phash: null, updated_at: '2026-01-01 00:00:00', original: `${hash('h' + key)}.png`, thumbnail: `${hash('h' + key)}.webp`, colors: [], embedding: null, ...data } });

async function pulls() {
  const file = Buffer.from('a picture'), right = crypto.createHash('sha256').update(file).digest('hex');
  const lost = `${hash('hlost')}.png`;
  const friendly = (page: (since: number, n: number) => object | number, files: (name: string) => Buffer | number | 'cut', pending: string[] = []) => {
    const asked: string[] = []; let n = 0;
    const reply: Reply = async (req, _, res) => {
      const url = new URL(req.url!, 'http://x');
      const key = responseKey(keys, String(req.headers['x-muse-nonce']));
      const sealed = (body: unknown) => { const { iv, body: out } = seal(key, Buffer.from(JSON.stringify(body))); res.writeHead(200, { 'x-muse-iv': iv }); res.end(out); };
      if (url.pathname !== '/v1/poke' && !url.pathname.startsWith('/v1/files')) asked.push(url.pathname + (url.pathname === '/v1/rows' ? url.searchParams.get('refs') : url.search));
      if (url.pathname === '/v1/changes') { const p = page(Number(url.searchParams.get('since')), (n += 1)); return typeof p === 'number' ? json(res, p, {}) : sealed(p); }
      if (url.pathname === '/v1/pending') return sealed(pending);
      if (url.pathname === '/v1/rows') return sealed([{ tbl: 'folders', key: 'late', version: 4000, origin: friend, deleted: false, data: { id: 'late', name: 'Late', parent_id: null, sort_order: 0, color: null, created_at: '2026-01-01 00:00:00', updated_at: '2026-01-01 00:00:00' } }]);
      if (url.pathname.startsWith('/v1/files/')) {
        const f = files(url.pathname.split('/').at(-1)!);
        if (typeof f === 'number') return json(res, f, {});
        const { iv, stream } = sealStream(key);
        res.writeHead(200, { 'x-muse-iv': iv });
        if (f === 'cut') { stream.write(file); stream.once('data', (d) => { res.write(d); setTimeout(() => res.destroy(), 50); }); return; }
        stream.pipe(res); stream.end(f); return;
      }
      return sealed({ ok: true });
    };
    return { reply, asked };
  };
  const meet = (what: string, friendOf: () => ReturnType<typeof friendly>, config: object = paired, wait = 4000) => same(what, config, async (m) => {
    const { reply, asked } = friendOf();
    const server = await pretend(reply);
    await m.engine.addPeer({ deviceId: friend, name: 'Friend', tag: keys.tag, host: '127.0.0.1', port: server.port });
    await pause(wait);
    const lib = path.join(m.dir, 'library');
    const list = (d: string) => fs.readdirSync(path.join(lib, d)).sort();
    const end = { asked, peers: m.state().peers, summaries: m.summaries, cursors: JSON.parse(fs.readFileSync(path.join(m.dir, 'sync.json'), 'utf-8')).cursors, originals: list('originals'), thumbnails: list('thumbnails'),
      images: m.db.prepare('SELECT id, thumbnail_path IS NOT NULL AS thumb, folder_id FROM images ORDER BY id').all(), folders: m.db.prepare('SELECT id FROM folders ORDER BY id').all(),
      logs: m.logs.filter((l) => /receiving|took|skipping|new change log/.test(l)) };
    server.closeAllConnections(); server.close();
    return end;
  });
  const page = (rows: object[], more = {}) => ({ epoch: 'x', rows, next: 7, latest: 7, more: false, ...more });
  const pic = image('pic', { hash: right, original: `${right}.png`, folder_id: 'late' });
  await Promise.all([
    meet('pulling files, some of them gone', () => friendly(() => page([image('lost', {}), pic, image('bare', { hash: hash('bare'), original: `${hash('bare')}.png` })]),
      (name) => (name === lost ? 404 : name === `${right}.png` ? file : name.endsWith('.webp') ? (name.startsWith(hash('hbare')) ? 404 : file) : 404), [`${right}.png`, lost, 'nonsense'])),
    meet('pulling a file that is not what it should be', () => friendly(() => page([image('pic', { hash: right, original: `${right}.png` })]), () => Buffer.from('another'), [`${right}.png`])),
    meet('pulling a file that is cut off', () => friendly(() => page([image('pic', { hash: right, original: `${right}.png` })]), () => 'cut', [`${right}.png`])),
    meet('pulling when its log started over', () => friendly((since) => page([], { epoch: 'new', next: since ? 9 : 4 }), () => 404), { ...paired, cursors: { [friend]: { epoch: 'old', seq: 6 } } }),
    meet('pulling pages', () => friendly((since) => page([{ tbl: 'folders', key: `p${since}`, version: 5000, origin: friend, deleted: false, data: { id: `p${since}`, name: `p${since}`, parent_id: null, sort_order: 0, color: null, created_at: '2026-01-01 00:00:00', updated_at: '2026-01-01 00:00:00' } }], { next: since + 1, more: since < 4 }), () => 404)),
    meet('pulling from one that forgot this computer', () => friendly(() => 403, () => 404), paired, 1500),
    meet('pulling from one that fails', () => friendly(() => 500, () => 404), paired, 1500),
    // Once when it's found, and again a minute after starting, with nobody having said anything.
    meet('pulling every minute', () => friendly(() => page([]), () => 404), paired, 63_000),
    // Quietly after 5, 15 and 30 more seconds, and then it shows.
    meet('pulling from one that keeps failing', () => friendly(() => 500, () => 404), paired, 53_000),
  ]);
}

// MARK: - Settings

async function settings() {
  for (const [what, config] of Object.entries({ 'sync.json that is missing': null, 'sync off': { enabled: false, name: ' My Mac ' }, 'sync.json with nonsense': { enabled: 'yes', name: 5, group: { id: 1 }, peers: 'x', cursors: null }, 'a key that cannot be unsealed': { ...paired, group: { id: 'g', sealedKey: 'ss:abc' } }, 'a pairing': paired })) {
    await same(`starting with ${what}`, config, async (m) => {
      await pause(120);
      const start = m.state();
      const names: unknown[] = [];
      for (const name of ['  Studio  ', '🖥'.repeat(40), 'x'.repeat(80), '   ', 'Last']) { await m.engine.setName(name); await pause(80); names.push(m.state().name); }
      await m.engine.setEnabled(true); await m.engine.setEnabled(true); await pause(120);
      const on = m.state();
      await m.engine.leave(); await pause(120);
      const left = m.state();
      await m.engine.setEnabled(false); await pause(120);
      const mode = (fs.statSync(path.join(m.dir, 'sync.json')).mode & 0o777).toString(8);
      return { start, names, on, left, off: m.state(), file: fs.readFileSync(path.join(m.dir, 'sync.json'), 'utf-8'), mode };
    });
  }
}

Promise.all([whoAsks(), askedToPair(), asks(), pulls(), settings()]).then(() => {
  console.log(failures ? `${failures} checks failed` : 'everything matches');
  process.exit(failures ? 1 : 0);
});
