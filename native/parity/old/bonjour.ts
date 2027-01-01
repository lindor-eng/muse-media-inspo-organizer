// 1.6.0 and two Rust engines finding each other through real Bonjour packets, which stay on this
// computer.
import fs from 'node:fs';
import path from 'node:path';
import Database from 'better-sqlite3';
import * as sqliteVec from 'sqlite-vec';
import { runMigrations } from '../../../src/main/database/schema';
import { BonjourDiscovery } from '../../../src/main/sync/discovery';
import type { SyncState } from '../../../src/shared/sync-state';
import { makeEngine } from './sync';

const root = path.join(process.env.MUSE_WORK!, process.env.MUSE_LONG ? 'bonjour-long' : 'bonjour');
const pause = (ms: number) => new Promise((done) => setTimeout(done, ms));
function made(name: string) {
  const dir = path.join(root, name);
  for (const d of ['originals', 'thumbnails']) fs.mkdirSync(path.join(dir, 'library', d), { recursive: true });
  const db = new Database(path.join(dir, 'library', 'library.db'));
  db.pragma('journal_mode = WAL'); sqliteVec.load(db); runMigrations(db);
  const m = { name, db, state: {} as SyncState, changes: 0, logs: [] as string[], engine: makeEngine({
    db, libraryPath: path.join(dir, 'library'), configFile: path.join(dir, 'sync.json'), defaultName: () => name, createDiscovery: () => new BonjourDiscovery(), log: (l) => { m.logs.push(l); if (process.env.VERBOSE) console.log(`    ${name} ${l}`); },
    sealer: { seal: (b) => `test:${b.toString('base64')}`, open: (s) => Buffer.from(s.slice(5), 'base64') },
  }) };
  m.engine.on('state', (s: SyncState) => { m.state = s; });
  return m;
}
type Made = ReturnType<typeof made>;
let failures = 0;
async function expect(what: string, condition: () => boolean, within = 8000) {
  const start = Date.now();
  while (!condition() && Date.now() - start < within) await pause(50);
  const ok = condition();
  if (!ok) failures += 1;
  console.log(`${ok ? 'ok   ' : 'FAIL '} ${what} (${Date.now() - start} ms)`);
  if (!ok) for (const m of all) console.log(`    ${m.name}: ${JSON.stringify(m.state)}\n      ${m.logs.slice(-4).join('\n      ')}`);
}
// Another run of this may be going on, and is found as well.
const near = (m: Made) => (m.state.nearby ?? []).filter((n) => all.some((o) => o.state.deviceId === n.deviceId)).map((n) => n.name).join();
const online = (m: Made) => (m.state.peers ?? []).filter((p) => p.online).map((p) => p.name).join();

const [old, a, b] = ['Old', 'Rusty', 'Rusty too'].map(made);
const all = [old, a, b];
async function pair(asker: Made, asked: Made) {
  await asker.engine.pair(asked.state.deviceId);
  await expect(`${asker.name} asks ${asked.name}`, () => asked.state.incomingPair?.code === asker.state.outgoingPair?.code && asker.state.outgoingPair?.phase === 'confirm');
  asked.engine.respondToPair(asked.state.incomingPair!.session, true);
  await asker.engine.confirmPair();
  // Until then it's too busy to be asked itself.
  await expect('that is put away', () => !asker.state.outgoingPair);
}
async function main() {
  await old.engine.setEnabled(true);
  await a.engine.setEnabled(true);
  await expect('1.6.0 finds Rust', () => near(old) === 'Rusty');
  await expect('Rust finds 1.6.0', () => near(a) === 'Old');
  await b.engine.setEnabled(true);
  await expect('all find each other', () => near(old) === 'Rusty,Rusty too' && near(a) === 'Old,Rusty too' && near(b) === 'Old,Rusty');
  await a.engine.setName('Zoë’s Mac 🖥');
  await expect('a new name reaches both', () => near(old) === 'Rusty too,Zoë’s Mac 🖥' && near(b) === 'Old,Zoë’s Mac 🖥');
  await old.engine.setName('Older');
  await expect("and so does 1.6.0's", () => near(a) === 'Older,Rusty too' && near(b) === 'Older,Zoë’s Mac 🖥');
  await pair(a, old);
  await pair(b, a);
  await expect('paired, one through another, all are online', () => all.every((m) => m.state.peers.filter((p) => p.online).length === 2 && !near(m)));
  old.db.exec("INSERT INTO folders (id, name) VALUES ('x', 'From 1.6.0')");
  await expect('a change reaches both', () => [a, b].every((m) => (m.db.prepare("SELECT COUNT(*) n FROM folders WHERE id = 'x'").get() as { n: number }).n === 1));
  a.engine.nudge('wake');
  await expect('looking afresh after waking loses nobody', () => a.logs.some((l) => l.includes('after waking')));
  await pause(1500);
  await expect('so all are still online', () => all.every((m) => m.state.peers.filter((p) => p.online).length === 2));
  if (process.env.MUSE_LONG) {
    let gone = 0;
    for (const m of all) m.engine.on('state', (s: SyncState) => { if (s.peers.some((p) => !p.online)) { gone += 1; console.log(`    ${m.name} lost ${s.peers.filter((p) => !p.online).map((p) => p.name)}`); } });
    await pause(165_000);
    await expect('nor does anyone go missing in the next minutes', () => gone === 0 && all.every((m) => m.state.peers.filter((p) => p.online).length === 2));
  }
  await a.engine.setEnabled(false);
  await expect('one that turns sync off is gone at once', () => !online(old).includes('Zoë') && !online(b).includes('Zoë'), 2000);
  await a.engine.setEnabled(true);
  await expect('and is back when it turns it on', () => online(old).includes('Zoë') && online(b).includes('Zoë'));
  await old.engine.setEnabled(false);
  await expect('1.6.0 too', () => !online(a).includes('Older') && !online(b).includes('Older'), 2000);
  await a.engine.leave();
  await expect('one that leaves is nearby again', () => near(b).includes('Zoë') && near(a) === 'Rusty too');
  for (const m of all) { await m.engine.stop(); m.db.close(); }
  console.log(failures ? `${failures} failed` : 'everything works');
  process.exit(failures ? 1 : 0);
}
void main();
