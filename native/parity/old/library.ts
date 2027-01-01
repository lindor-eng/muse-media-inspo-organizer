// Does a list of things to a library through 1.6.0's own code; see `core/examples/library.rs`.
//   library.cjs run < operations.json     (the library is in MUSE_USER_DATA_DIR)
//   library.cjs dump                      everything in the library
// Both write to MUSE_OUT.
//   library.cjs fill                      a new library with a bit of everything in it
//   library.cjs make <schema.cjs>         a small library with an earlier version's tables
import fs from 'node:fs';
import crypto from 'node:crypto';
import path from 'node:path';
import Database from 'better-sqlite3';
import * as sqliteVec from 'sqlite-vec';
import { initDatabase } from '../../../src/main/database/connection';
import { loadSimilarityPrefs, saveSimilarityPrefs } from '../../../src/main/database/similarity-prefs';
import { summarizeReleaseNotes } from '../../../src/renderer/lib/release-notes';
import { asked, sent } from './electron';
import { ensureOllamaServer, isModelAvailable, pullModel, stopOllamaServer } from '../../../src/main/ai/ollama-server';
import { browserExtensionId, installedExtensionDir, syncBrowserExtension } from '../../../src/main/browser-extension';
import { isCaptureServerListening, startCaptureServer, stopCaptureServer } from '../../../src/main/capture-server';
import { registerSettingsIpc } from '../../../src/main/settings-ipc';
import { checkForUpdate, downloadUpdate, isNewerVersion } from '../../../src/main/updater';
import { OLLAMA_FAILURE_MESSAGE } from '../../../src/shared/ollama-status';
import { backfillMissingPalettes, extractAndStoreColors } from '../../../src/main/color-extractor';
import { clearDragStaging, isStagedDragPath, startDragOut } from '../../../src/main/drag-out';
import { exportLibrary } from '../../../src/main/library-export';
import { applyImport, cancelImport, inspectImport } from '../../../src/main/library-import';
import { sweepTrash } from '../../../src/main/trash-sweeper';
import { importFiles, importFromBuffer, importFromUrl } from '../../../src/main/importer';
import { autoTagImage, CAPTIONS_VERSION } from '../../../src/main/ai/auto-tagger';
import { imagesNeedingCaptionUpgrade } from '../../../src/main/ai/caption-sweep';
import { upgradeEmbeddingIndexIfNeeded } from '../../../src/main/ai/embeddings';
import { findSimilarImagesWithPreviews, generateAndStoreEmbedding, searchByText, searchForMoodboard } from '../../../src/main/ai/natural-search';
import { registerIpcHandlers } from '../../../src/main/ipc-handlers';
import { getPreferences, setPreferences } from '../../../src/main/preferences';
import { buildContactSheet, probeDurationMs } from '../../../src/main/video';
import { describeImportStatus } from '../../../src/shared/import-status';
import { formatDuration } from '../../../src/shared/media-type';
import { applyRows, missingFiles, missingReferences, pendingFiles, readChanges, readRows, wanted } from '../../../src/main/sync/changes';
import { startSync } from '../../../src/main/sync/index';
import { claimDeviceIdentity, markImageChanged } from '../../../src/main/sync/schema';

// Its Ollama is always at one address; send what's meant for that to the stand-in.
const realFetch = globalThis.fetch;
globalThis.fetch = ((url: string, init?: RequestInit) =>
  realFetch(String(url).startsWith('https://api.github.com/') ? process.env.MUSE_RELEASES ?? 'http://127.0.0.1:1' : /^http:\/\/(127\.0\.0\.1|localhost):\d+\/api\//.test(String(url)) ? String(url).replace(/^http:\/\/[^/]+/, process.env.MUSE_OLLAMA ?? 'http://127.0.0.1:1') : url, init)) as typeof fetch;

type Handler = (event: unknown, ...args: never[]) => unknown;

function handlers(db: Database.Database): Map<string, Handler> {
  const all = new Map<string, Handler>();
  const hooks = registerIpcHandlers(db, { handle: (name: string, handler: Handler) => all.set(name, handler) } as never);
  const add = (name: string, does: (...args: never[]) => unknown) => all.set(name, (_, ...args) => does(...args));
  // What follows from changing a setting comes with it.
  const settings = () => { if (!asked.size) registerSettingsIpc(db, hooks.importCaptured); };
  // Only the colours: nothing uses the rows' own ids.
  const colors = all.get('colors:getForImage')!;
  add('colors:getForImage', (id) => (colors(null, id) as { hex_color: string; percentage: number }[]).map(({ hex_color, percentage }) => ({ hex_color, percentage })));
  add('similarity:load', () => loadSimilarityPrefs(db));
  add('similarity:save', (patch) => saveSimilarityPrefs(db, patch));
  add('preferences:get', () => getPreferences());
  add('preferences:set', (patch) => { settings(); return setPreferences(patch); });
  add('test:colors', async (id: string, file: string) => {
    await extractAndStoreColors(db, id, file);
    return all.get('colors:getForImage')!(null, id as never);
  });
  add('test:withoutPalettes', () =>
    (db.prepare(`SELECT i.id FROM images i LEFT JOIN image_colors c ON c.image_id = i.id
      WHERE i.is_trashed = 0 AND i.thumbnail_path IS NOT NULL AND length(trim(i.thumbnail_path)) > 0 AND c.image_id IS NULL
      GROUP BY i.id`).all() as { id: string }[]).map((r) => r.id));
  const files = path.join(process.env.MUSE_USER_DATA_DIR!, 'library');
  add('sync:read', (since: number, limit: number) => readChanges(db, since, limit));
  add('sync:pending', (since: number) => pendingFiles(db, since));
  add('sync:rows', (refs: never[]) => readRows(db, refs));
  add('sync:missing', (rows: never[]) => ({ rows: missingReferences(db, rows), files: missingFiles(files, rows).map((f) => [f.kind, f.name, f.hash]), wanted: wanted(db, rows).length }));
  add('sync:apply', (rows: never[]) => { const r = applyRows(db, files, rows); return [r.applied, r.added, r.removed, r.changed]; });
  add('test:claimDevice', (machine: string) => claimDeviceIdentity(db, machine));
  add('test:markChanged', (id: string) => markImageChanged(db, id));
  // What the window would show for each stage of an import, with the results.
  add('import', async (paths: string[], folder: string | null) => {
    const stages: string[] = [];
    const say = (status: Parameters<typeof describeImportStatus>[0]) => stages.push(describeImportStatus(status));
    const { results, bundles, emptySources, ...totals } = await importFiles(db, paths, folder, say as never);
    say({ phase: 'done', ...totals, emptySources: emptySources.length });
    return { results, bundles, emptySources: emptySources.length, ...totals, stages };
  });
  add('import:address', (url: string, folder: string | null) => importFromUrl(db, url, folder));
  add('import:bytes', (base64: string, filename: string, folder: string | null) => importFromBuffer(db, Buffer.from(base64, 'base64'), filename, folder));
  add('ai:describe', async (id: string, refresh: boolean) => { await autoTagImage(db, id, { refresh }); return null; });
  add('ai:index', (id: string, file: string) => generateAndStoreEmbedding(db, id, file));
  add('ai:search', (query: string, limit: number, floor: boolean) => searchByText(db, query, limit, { applySimilarityFloor: floor }));
  add('ai:moodboard', async (prompt: string, limit: number, look: boolean) => {
    const stages: unknown[] = [];
    const found = await searchForMoodboard(db, prompt, limit, { visionRerank: look, onProgress: (p) => stages.push([p.stage, p.current ?? null, p.total ?? null]) });
    return { found, stages };
  });
  add('ai:similar', async (id: string, colors: boolean) => {
    const { matches, emptyHint, meta } = await findSimilarImagesWithPreviews(db, id, { refineModes: colors ? ['colors'] : [] });
    return { matches: matches.map((m) => [m.image.id, m.similarity]), hint: emptyHint ?? null, meta: meta ? [meta.sourceHadEmbeddingBefore, meta.peerCandidatesWithEmbedding, meta.similarityFloor, meta.minCosine, meta.maxResultsRequested, Boolean(meta.refineModesApplied)] : null };
  });
  add('ai:upgrade', async () => { let last: unknown = null; const done = await upgradeEmbeddingIndexIfNeeded(db, (c, t) => { last = [c, t]; }); return { done: done && [done.reembedded, done.total], last }; });
  add('ai:outdated', () => imagesNeedingCaptionUpgrade(db, CAPTIONS_VERSION));
  // The app as a whole, with what it told the window.
  const totals = ({ results, bundles, emptySources, ...rest }: Awaited<ReturnType<typeof importFiles>>) => ({ results, bundles, emptySources: emptySources.length, ...rest });
  add('app:import', async (paths: string[], folder: string | null) => totals((await all.get('import:files')!(null, paths as never, folder as never)) as never));
  add('app:address', (url: string, folder: string | null) => all.get('import:url')!(null, url as never, folder as never));
  add('app:bytes', (base64: string, filename: string, folder: string | null) => all.get('import:buffer')!(null, { bytes: Buffer.from(base64, 'base64'), filename } as never, folder as never));
  add('app:captured', (base64: string, filename: string) => hooks.importCaptured(Buffer.from(base64, 'base64'), filename));
  add('app:reanalyze', async (ids: string[]) => { await all.get('ai:reanalyzeImages')!(null, ids as never); return null; });
  add('app:reanalyzeAll', () => (all.get('ai:reanalyzeAll')!(null) as { queued: number }).queued);
  add('app:upgradeCaptions', () => hooks.queueCaptionUpgradeIfNeeded());
  add('app:palettes', async () => { await backfillMissingPalettes(db); return null; });
  add('app:sweep', () => sweepTrash(db));
  add('app:wait', async () => {
    for (let quiet = 0, last = sent.length; quiet < 8; await new Promise((r) => setTimeout(r, 100))) {
      quiet = sent.length === last ? quiet + 1 : 0;
      last = sent.length;
    }
    return null;
  });
  // What sync says of itself is asked for with `sync:state`.
  add('app:events', () => sent.splice(0).filter(([channel]) => channel !== 'sync:state').map(([channel, payload]) => {
    const { current, total, status } = (payload ?? {}) as { current: number; total: number; status: string };
    if (channel === 'import:progress') return ['import', describeImportStatus(payload as never)];
    if (channel === 'autotag:progress') return ['tagging', current, total, status];
    if (channel === 'embedding:progress') return ['indexing', current, total, status];
    if (channel === 'library:import:dropped') return ['bundle', payload];
    return [channel === 'files-imported' ? 'changed' : channel];
  }));
  // As `index.ts` does, which can't run here because it opens a window.
  add('app:start', () => {
    if (getPreferences().acceptCaptures) startCaptureServer(hooks.importCaptured);
    settings();
    syncBrowserExtension();
    startSync(db);
    return null;
  });
  add('sync:state', () => asked.get('sync:getState')!());
  add('sync:setName', (name: string) => { asked.get('sync:setName')!(null, name); return null; });
  add('app:stop', () => { stopCaptureServer(); stopOllamaServer(); return null; });
  add('app:listening', () => isCaptureServerListening());
  // Its size depends on when it was last tidied.
  const databaseBytes = () => ['', '-wal', '-shm'].reduce((n, end) => n + (fs.statSync(path.join(process.env.MUSE_USER_DATA_DIR!, `library/library.db${end}`), { throwIfNoEntry: false })?.size ?? 0), 0);
  add('app:libraryInfo', async () => {
    const { items, trashed, bytes } = (await asked.get('library:info')!()) as { items: number; trashed: number; bytes: number };
    return { items, trashed, bytes: bytes - databaseBytes() };
  });
  add('app:checkForUpdate', async () => {
    const { updateAvailable, info, error } = await checkForUpdate();
    setPreferences({ lastUpdateCheck: { at: Date.now(), upToDate: !updateAvailable && !error, latestVersion: info?.version ?? null, error: error ?? null } });
    if (info) delete (info as Partial<typeof info>).currentVersion;
    return { update: info ?? null, error: error ?? null };
  });
  add('update:isNewer', (candidate: string, current: string) => isNewerVersion(candidate, current));
  add('update:summarize', (notes: string) => summarizeReleaseNotes(notes));
  add('update:download', async (info: Parameters<typeof downloadUpdate>[0]) => {
    let last: unknown = null;
    const file = await downloadUpdate(info, (p) => { last = [p.completed, p.total]; });
    return { name: path.basename(file), hash: crypto.createHash('sha256').update(fs.readFileSync(file)).digest('hex'), last };
  });
  add('engine:start', async () => {
    const { running, reason, detail } = await ensureOllamaServer();
    return running ? { running } : { running, message: OLLAMA_FAILURE_MESSAGE[reason!], detail: detail ?? null };
  });
  add('engine:status', async () => {
    settings();
    const s = (await asked.get('ai:status')!()) as { engineRunning: boolean; visionReady: boolean; embedReady: boolean };
    return [s.engineRunning, s.visionReady, s.embedReady];
  });
  add('engine:hasModel', (model: string) => isModelAvailable(model));
  add('engine:pull', async (model: string) => {
    const said: unknown[] = [];
    let error: string | null = null;
    try { await pullModel(model, (p) => said.push([p.status, p.total ?? 0, p.completed ?? 0])); } catch (err) { error = (err as Error).message; }
    return { said, error };
  });
  add('extension:install', () => { syncBrowserExtension(); return installedExtensionDir(); });
  add('extension:id', () => browserExtensionId());
  add('test:until', async (file: string) => { while (!fs.existsSync(file)) await new Promise((r) => setTimeout(r, 10)); return null; });
  add('test:pause', async (ms: number) => { await new Promise((r) => setTimeout(r, ms)); return null; });
  add('test:sql', (sql: string) => { db.exec(sql); return null; });

  const hash = (bytes: Buffer) => crypto.createHash('sha256').update(bytes).digest('hex');
  const dated = (ms: number, from: number) => (ms >= from ? 'just now' : Math.round(ms));
  add('drag', async (ids: string[]) => {
    const from = Date.now();
    let drag: { files: string[]; icon: { png: Buffer } } | null = null;
    await startDragOut({ startDrag: (item: never) => { drag = item; } } as never, ids.map((id) => all.get('images:getById')!(null, id as never)).filter(Boolean) as never);
    if (!drag) return null;
    const { files, icon } = drag as { files: string[]; icon: { png: Buffer } };
    return { files, picture: hash(icon.png), about: files.map((f) => [path.basename(f), hash(fs.readFileSync(f)), dated(fs.statSync(f).mtimeMs, from)]) };
  });
  add('drag:holds', (file: string) => isStagedDragPath(file));
  add('drag:clear', () => { clearDragStaging(); return null; });

  let session = '';
  const steps = (events: { phase: string }[]) => {
    // Exporting, it says it's finishing before it starts on the files.
    const order = ['snapshot', 'archive', 'extract', 'inspect', 'apply', 'finalize'];
    return events.sort((a, b) => order.indexOf(a.phase) - order.indexOf(b.phase));
  };
  const scratch = () => fs.readdirSync(process.env.TMPDIR!).filter((n) => /^muse-(im|ex)port-/.test(n)).length;
  add('bundle:export', async (to: string) => {
    const said: { phase: string }[] = [];
    const { originalsCount, thumbnailsCount, bytes } = await exportLibrary(db, to, (p) => said.push(p));
    return { originals: originalsCount, thumbnails: thumbnailsCount, whole: bytes === fs.statSync(to).size, steps: steps(said), scratch: scratch() };
  });
  add('bundle:inspect', async (file: string) => {
    const said: { phase: string }[] = [];
    const found = await inspectImport(db, file, (p) => said.push(p));
    session = found.sessionId;
    const picture = (url: string | null) => (url ? hash(Buffer.from(url.split(',')[1], 'base64')) : null);
    return { total: found.totalIncoming, new: found.newCount, steps: steps(said), duplicates: found.duplicates.map((d) => ({
      hash: d.hash, filename: d.filename, localId: d.localId,
      incoming: [d.incomingTitle, d.incomingFolderName, d.incomingTagNames, d.incomingIsTrashed, picture(d.incomingThumbDataUrl)],
      local: [d.localTitle, d.localFolderName, d.localTagNames, d.localIsTrashed, picture(d.localThumbDataUrl)] })) };
  });
  add('bundle:apply', async (replace: string[]) => {
    const said: { phase: string }[] = [];
    const done = await applyImport(db, { sessionId: session, decisions: Object.fromEntries(replace.map((h) => [h, 'replace' as const])) }, (p) => said.push(p));
    return { ...done, steps: steps(said) };
  });
  // It leaves a bundle it couldn't read unpacked, which the Rust one doesn't.
  add('bundle:cancel', () => { cancelImport(session); return 0; });
  add('status', (status) => describeImportStatus(status));
  add('duration', (ms: number | null) => formatDuration(ms));
  add('video:length', (file: string) => probeDurationMs(file));
  add('video:sheet', async (file: string, ms: number | null) => {
    const { png, timestampsSeconds } = await buildContactSheet(file, ms);
    return { png: crypto.createHash('sha256').update(png).digest('hex'), bytes: png.length, times: timestampsSeconds };
  });
  return all;
}

function fill(value: unknown, results: unknown[]): unknown {
  if (typeof value === 'string' && value.startsWith('@/')) return path.join(process.env.MUSE_USER_DATA_DIR!, value.slice(2));
  if (typeof value === 'string' && value.startsWith('$')) {
    const [n, ...keys] = value.slice(1).split('.');
    return keys.reduce((from, key) => (from as Record<string, unknown>)[key], results[Number(n)]);
  }
  if (Array.isArray(value)) return value.map((v) => fill(v, results));
  if (value && typeof value === 'object') return Object.fromEntries(Object.entries(value).map(([k, v]) => [k, fill(v, results)]));
  return value;
}

/** Tables sqlite-vec and FTS5 keep for themselves aren't read; what's in them is. */
function dump(db: Database.Database): unknown {
  const schema = db.prepare("SELECT type, name, sql FROM sqlite_master WHERE name NOT LIKE 'sqlite_%' ORDER BY type, name").all() as { type: string; name: string; sql: string }[];
  const inner = /^(image_embeddings|images_fts)_/;
  const rows: Record<string, unknown> = {};
  for (const { type, name } of schema) {
    if (type !== 'table' || inner.test(name) || name === 'images_fts') continue;
    const order = name === 'image_embeddings' ? '(SELECT rowid FROM images WHERE id = image_id), image_id' : name === 'settings' ? 'key' : 'rowid';
    rows[name] = db.prepare(`SELECT * FROM ${name} ORDER BY ${order}`).all();
  }
  const columns = (db.prepare('PRAGMA table_info(images)').all() as { name: string }[]).map((c) => c.name);
  const check = db.pragma('integrity_check', { simple: true });
  const library = path.join(process.env.MUSE_USER_DATA_DIR!, 'library');
  const files = Object.fromEntries(['originals', 'thumbnails'].map((dir) => [dir, fs.readdirSync(path.join(library, dir)).sort()
    .map((name) => [name, crypto.createHash('sha256').update(fs.readFileSync(path.join(library, dir, name))).digest('hex')])]));
  return { files, schema: schema.map((s) => ({ ...s, sql: s.sql?.replace(/\s+/g, ' ') })), columns, check, rows };
}

/** The same each time. Many pictures share an import time, as a big drop's do. */
function fillLibrary(db: Database.Database): void {
  const dir = path.join(process.env.MUSE_USER_DATA_DIR!, 'library');
  let seed = 7;
  const random = () => ((seed = (seed * 1103515245 + 12345) % 2147483648) / 2147483648);
  const pick = <T,>(from: T[]) => from[Math.floor(random() * from.length)];
  const words = ['poster', 'Poster', 'type', 'colour', 'grid', 'neon', 'über', 'Zine', 'brutalism', '東京', 'layout', '3d', 'café', 'map', 'ui'];
  const pictures: string[] = JSON.parse(process.env.MUSE_PICTURES ?? '[]');
  const boards = ['Posters', 'Type', 'Site ideas', 'ideas', 'Empty', 'Deep', 'Deeper'];
  db.transaction(() => {
    boards.forEach((name, i) => db.prepare('INSERT INTO folders (id, name, parent_id, sort_order, color, created_at) VALUES (?, ?, ?, ?, ?, ?)')
      .run(`b${i}`, name, i > 4 ? `b${i - 1 === 4 ? 0 : i - 1}` : null, i > 4 ? 0 : Math.floor(i / 2), i % 3 ? null : '#336699', `2026-0${i + 1}-01 09:00:00`));
    words.forEach((name, i) => db.prepare('INSERT INTO tags (id, name, color) VALUES (?, ?, ?)').run(`t${i}`, name, i % 4 ? null : '#ff0066'));
    for (let i = 0; i < 400; i++) {
      const id = `p${(i * 37) % 400}`;
      const type = pick(['png', 'jpg', 'gif', 'mp4', 'webp', 'svg']);
      const trashed = random() < 0.1 ? 1 : 0;
      const when = `2026-08-${10 + Math.floor(i / 60)} 12:00:0${Math.floor(random() * 2)}`;
      db.prepare(`INSERT INTO images (id, filename, original_path, thumbnail_path, title, notes, alt_text, source_url, rating, width, height, file_size, file_type, hash, is_trashed, trashed_at, folder_id, created_at, updated_at, imported_at, file_created_at, duration_ms, captions_version, phash, indexed_chromatic, indexed_hue_bucket, indexed_hue_strength)
        VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)`).run(
        id, `${id}.${type}`, path.join(dir, 'originals', `${id}.${type}`), random() < 0.05 ? null : pictures.length ? pictures[i % pictures.length] : `/thumbnails/${id}.webp`, random() < 0.1 ? '' : `Picture ${pick(words)}`,
        random() < 0.5 ? '' : `Notes on ${pick(words)}`, random() < 0.1 ? '' : `A ${pick(words)}`, '', Math.floor(random() * 6), 100 + i, 300 + (i % 2), i * 1000, type, `hash${i}`,
        trashed, trashed ? when : null, random() < 0.4 ? pick(['b0', 'b1', 'b2', 'b3', 'b5', 'b6']) : null, when, when, when, random() < 0.5 ? null : '2025-01-02T03:04:05.678Z',
        type === 'mp4' ? 1234 + i : null, 1 + (i % 2), i % 3 ? Buffer.from([i & 255, 1, 2, 3, 4, 5, 6, 255]) : null, i % 2, i % 12, random());
      for (const t of new Set([pick(words), pick(words), pick(words)].slice(0, Math.floor(random() * 4)))) {
        const tag = words.indexOf(t);
        if (tag !== 12) db.prepare('INSERT INTO image_tags (image_id, tag_id, is_auto, confidence) VALUES (?, ?, ?, ?)').run(id, `t${tag}`, i % 2, i % 2 ? random() : null);
      }
      if (random() < 0.9) for (let c = 0; c < 5; c++) db.prepare('INSERT INTO image_colors (id, image_id, hex_color, percentage, sort_order) VALUES (?, ?, ?, ?, ?)').run(`${id}-${c}`, id, `#${Math.floor(random() * 0xffffff).toString(16).padStart(6, '0')}`, random(), c === 4 ? 0 : c);
      if (random() < 0.8) db.prepare('INSERT INTO image_embeddings (image_id, embedding) VALUES (?, ?)').run(id, JSON.stringify(Array.from({ length: 768 }, () => random() - 0.5)));
    }
  })();
}

function make(schema: string): void {
  const dir = path.join(process.env.MUSE_USER_DATA_DIR!, 'library');
  fs.mkdirSync(dir, { recursive: true });
  const db = new Database(path.join(dir, 'library.db'));
  sqliteVec.load(db);
  (require(schema) as { runMigrations: (db: Database.Database) => void }).runMigrations(db);
  db.exec(`
    INSERT INTO folders (id, name, sort_order) VALUES ('f1', 'Posters', 0), ('f2', 'Type', 1);
    UPDATE folders SET parent_id = 'f1' WHERE id = 'f2';
    INSERT INTO tags (id, name) VALUES ('t1', 'poster'), ('t2', 'Poster');
    INSERT INTO images (id, filename, original_path, title, folder_id, imported_at) VALUES
      ('a', 'a.png', '/x/a.png', 'A', 'f1', '2026-05-02 10:00:00'), ('b', 'b.png', '/x/b.png', 'B', NULL, '2026-05-01 10:00:00');
    INSERT INTO image_tags (image_id, tag_id) VALUES ('a', 't1'), ('b', 't2'), ('b', 't1');
    INSERT INTO image_colors (id, image_id, hex_color, percentage) VALUES ('c1', 'a', '#ff0000', 1);`);
  const vectors = db.prepare("SELECT sql FROM sqlite_master WHERE name = 'image_embeddings'").get() as { sql: string } | undefined;
  const length = Number(vectors?.sql.match(/float\[(\d+)\]/)?.[1] ?? 0);
  if (length) for (const id of ['a', 'gone']) db.prepare('INSERT INTO image_embeddings (image_id, embedding) VALUES (?, ?)').run(id, JSON.stringify(Array.from({ length }, (_, i) => Math.sin(i))));
  db.close();
}

console.log = () => {};
if (process.argv[2] === 'make') {
  make(process.argv[3]);
  process.exit(0);
}
async function main(): Promise<void> {
  const db = initDatabase();
  if (process.argv[2] === 'fill') fillLibrary(db);
  else if (process.argv[2] === 'dump') {
    fs.writeFileSync(process.env.MUSE_OUT!, JSON.stringify(dump(db)));
  } else {
    const all = handlers(db);
    const results: unknown[] = [];
    for (const operation of JSON.parse(fs.readFileSync(0, 'utf-8')) as unknown[][]) {
      const [name, ...args] = operation.map((v) => fill(v, results));
      let result: unknown;
      try {
        const handler = all.get(name as string);
        if (!handler) throw new Error('1.6.0 has no such thing');
        // Some of 1.6.0's promises never settle; without the timer Node would just quit.
      const never = new Promise((_, no) => setTimeout(() => no(new Error('never finished')), /^(app:wait|test:until)$/.test(name as string) ? 60_000 : 8000).unref());
      const alive = setInterval(() => {}, 1000);
      result = (await Promise.race([handler(null, ...(args as never[])), never]).finally(() => clearInterval(alive))) ?? null;
      } catch (err) {
        result = { threw: `${name}: ${(err as Error).message}` };
      }
      results.push(JSON.parse(JSON.stringify(result)));
    }
    fs.writeFileSync(process.env.MUSE_OUT!, JSON.stringify(results));
  }
  db.close();
  process.exit(0);
}

main().catch((err) => {
  console.error(err);
  process.exit(1);
});
