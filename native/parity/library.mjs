// Does the same things to copies of a library with 1.6.0's own code and with the Rust core, then
// compares every answer and everything left in the database.
//   node parity/library.mjs [<user data folder>]
// It makes its own library; a folder given is tried too, and only ever copied, never opened.
import { spawn, execFileSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { createRequire } from 'node:module';
import { fileURLToPath, pathToFileURL } from 'node:url';

const native = path.dirname(path.dirname(fileURLToPath(import.meta.url)));
const repo = path.dirname(native);
const require = createRequire(path.join(repo, 'package.json'));
const work = fs.mkdtempSync(path.join(os.tmpdir(), 'muse-parity-'));
const old = path.join(work, 'library.cjs');
const rust = path.join(native, 'target/release/examples/library');
const given = process.argv[2] && path.resolve(process.argv[2]);
const started = Date.now();
let failures = 0;

const git = (...args) => execFileSync('git', args, { cwd: repo, encoding: 'utf-8' });

async function bundle(input, file) {
  const { build } = await import(pathToFileURL(require.resolve('rolldown')));
  await build({
    input, platform: 'node', logLevel: 'warn',
    external: ['better-sqlite3', 'sqlite-vec', 'sharp', /^node-vibrant/, 'bonjour-service'],
    resolve: { alias: { electron: path.join(native, 'parity/old/electron.ts') } },
    output: { file, format: 'cjs' },
  });
}

let spare = 6;
const waiting = [];
/** At most six programs at a time. */
async function run(...what) {
  if (spare > 0) spare--;
  else await new Promise((go) => waiting.push(go));
  try {
    return await start(...what);
  } finally {
    const next = waiting.shift();
    if (next) next();
    else spare++;
  }
}

function start(command, args, dir, input = '', env = {}) {
  return new Promise((done, fail) => {
    const child = spawn(command, args, {
      env: { ...process.env, ELECTRON_RUN_AS_NODE: '1', NODE_PATH: path.join(repo, 'node_modules'), MUSE_USER_DATA_DIR: dir, MUSE_REPO: repo, ...env },
    });
    let out = '', err = '';
    child.stdout.on('data', (d) => { out += d; });
    child.stderr.on('data', (d) => { err += d; });
    child.on('close', (code) => (code ? fail(new Error(`${path.basename(command)} ${args.join(' ')}: ${err || code}`)) : done(out)));
    child.stdin.end(input);
  });
}
const electron = path.join(repo, 'node_modules/.bin/electron');
let answers = 0;
async function ask(what, dir, input) {
  const file = path.join(work, `answer-${++answers}.json`);
  await run(electron, [old, what], dir, input, { MUSE_OUT: file });
  return JSON.parse(fs.readFileSync(file, 'utf-8'));
}
const oldRun = (dir, ops) => ask('run', dir, JSON.stringify(ops));
const rustRun = async (dir, ops) => JSON.parse(await run(rust, [dir], dir, JSON.stringify(ops)));
const dump = (dir) => ask('dump', dir);

/** Copies only the library and preferences, sharing the files' blocks. */
function copy(from, name) {
  const dir = path.join(work, name);
  fs.mkdirSync(dir, { recursive: true });
  if (from) for (const part of ['library', 'preferences.json']) {
    if (fs.existsSync(path.join(from, part))) execFileSync('cp', ['-cR', path.join(from, part), dir]);
  }
  return dir;
}

/** Boards with the same `sort_order` come in order of id, which is random for new ones. */
function byName(list, known) {
  const boards = list.length && list.every((x) => x?.name && 'sort_order' in x);
  const made = boards && list.some((x) => x.id.length === 36 && !known.has(x.id));
  return made ? [...list].sort((a, b) => a.sort_order - b.sort_order || (a.name < b.name ? -1 : 1)) : list;
}

/** New ids are random and new times are now, so number the first and blank the second. */
function tidy(value, known) {
  const names = new Map();
  const walk = (v, key) => {
    if (typeof v === 'string') {
      if (/^\d{4}-\d\d-\d\d \d\d:\d\d:\d\d$/.test(v) && Date.parse(`${v.replace(' ', 'T')}Z`) >= started - 2000) return 'now';
      return v.replace(/[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[0-9a-f]{4}-[0-9a-f]{12}|\b[0-9a-f]{32}\b/g, (id) => {
        if (known.has(id)) return id;
        if (!names.has(id)) names.set(id, `new#${names.size + 1}`);
        return names.get(id);
      });
    }
    if (typeof v === 'boolean') return Number(v);
    if (key === 'version' && v >= started - 2000) return 'now';
    if (v?.type === 'Buffer') return Buffer.from(v.data).toString('hex');
    if (key === 'phash' && Array.isArray(v)) return Buffer.from(v).toString('hex');
    if (Array.isArray(v)) return byName(v, known).map((x) => walk(x));
    if (v && typeof v === 'object') return Object.fromEntries(Object.entries(v).map(([k, x]) => [k, walk(x, k)]));
    return v;
  };
  return walk(value);
}

const near = (a, b) => typeof a === 'number' && typeof b === 'number' && Math.abs(a - b) < 1e-9;

function differences(a, b, at = '', found = []) {
  if (found.length > 5 || a === b || near(a, b)) return found;
  if (a && b && typeof a === 'object' && typeof b === 'object' && Array.isArray(a) === Array.isArray(b)) {
    for (const k of new Set([...Object.keys(a), ...Object.keys(b)])) differences(a[k] ?? null, b[k] ?? null, `${at}.${k}`, found);
  } else found.push(`${at}: 1.6.0 ${JSON.stringify(a)?.slice(0, 160)}, Rust ${JSON.stringify(b)?.slice(0, 160)}`);
  return found;
}

function report(what, a, b, known, note = '') {
  const found = differences(tidy(a, known), tidy(b, known));
  if (found.length) failures++;
  console.log(`${found.length ? '✗' : '✓'} ${what}${note}`);
  for (const f of found) console.log(`    ${f}`);
}

const withoutOurs = (d) => ({ ...d, rows: { ...d.rows, settings: d.rows.settings.filter((s) => s.key !== 'native_opened') } });
const idsIn = (d) => new Set(JSON.stringify(d).match(/[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[0-9a-f]{4}-[0-9a-f]{12}|\b[0-9a-f]{32}\b/g));

/** Both do `ops` to copies of `from`; answers, databases and preferences must match. */
async function both(what, from, ops) {
  const name = what.replace(/\W+/g, '-');
  const [a, b] = [copy(from, `${name}-old`), copy(from, `${name}-rust`)];
  const before = from ? await dump(copy(from, `${name}-before`)) : {};
  const known = from ? idsIn(before) : new Set();
  const [x, y] = await Promise.all([oldRun(a, ops), rustRun(b, ops)]);
  const threw = (v) => v.map((r) => (r?.threw ? 'threw' : r));
  if (process.env.VERBOSE) x.forEach((r, i) => { if (r?.threw || y[i]?.threw) console.log(`    1.6.0: ${r?.threw}\n    Rust:  ${y[i]?.threw}`); });
  const missing = [...x, ...y].filter((r) => /no such thing|doesn't do this/.test(r?.threw));
  if (missing.length) { failures++; console.log(`✗ ${what}: ${missing[0].threw}`); }
  if (ops.length) {
    const found = ops.flatMap((op, i) => differences(tidy(threw(x)[i], known), tidy(threw(y)[i], known)).map((f) => `${JSON.stringify(op).slice(0, 90)}${f}`));
    // Ids are numbered per answer here; that they line up between answers is checked together below.
    const together = found.length ? [] : differences(tidy(threw(x), known), tidy(threw(y), known));
    if (found.length + together.length) failures++;
    console.log(`${found.length + together.length ? '✗' : '✓'} ${what}: ${ops.length} answers, ${x.filter((r) => r?.threw).length} of them refusals`);
    for (const f of [...found, ...together].slice(0, 8)) console.log(`    ${f}`);
  }
  // 1.6.0's own reading of both, which also shows it opens what the Rust one wrote.
  const [da, db] = await Promise.all([dump(a), dump(b)]);
  const rows = Object.values(da.rows).reduce((n, r) => n + r.length, 0);
  report(`${what}: database`, da, withoutOurs(db), known, `, ${rows} rows, ${da.schema.length} tables, indexes and triggers`);
  const prefs = (dir) => { try { return fs.readFileSync(path.join(dir, 'preferences.json'), 'utf-8'); } catch { return null; } };
  if (prefs(a) !== prefs(b)) { failures++; console.log(`✗ ${what}: preferences.json\n${prefs(a)}\n${prefs(b)}`); }
  return { a, b };
}

const everything = [
  ['folders:getAll'], ['tags:getAll'], ['images:getCounts'], ['images:query', {}, 0, 0], ['images:query', {}], ['images:query', {}, 7, 5], ['images:query', {}, -1, 3],
  ['images:query', { is_trashed: true }, 0, 0], ['images:query', { is_trashed: false }, 0, 0], ['images:query', { untagged: true }, 0, 0],
  ['images:query', { folder_id: null }, 0, 0], ['images:query', { file_type: 'png' }, 0, 0], ['images:query', { file_type: 'mp4' }, 0, 0], ['similarity:load'], ['preferences:get'],
];

async function reading(from) {
  const { rows } = await dump(copy(from, 'look'));
  const ops = [...everything];
  for (const f of rows.folders) ops.push(['images:query', { folder_id: f.id }, 0, 0]);
  for (const t of rows.tags.slice(0, 150)) ops.push(['images:query', { tag_ids: [t.id] }, 0, 0]);
  ops.push(['images:query', { tag_ids: rows.tags.slice(0, 5).map((t) => t.id), untagged: false }, 0, 0], ['images:getById', 'nobody'], ['test:withoutPalettes']);
  for (const i of rows.images) ops.push(['images:getById', i.id], ['tags:getForImage', i.id], ['colors:getForImage', i.id]);
  return { ops, rows };
}

function changing(rows) {
  const [i, j, k, l, m] = rows.images.filter((r) => !r.is_trashed).map((r) => r.id);
  const ops = [];
  const add = (...op) => ops.push(op) - 1;
  const board = add('folders:create', 'Örtlich "quoted" ', null);
  const inner = add('folders:create', 'Inside', `$${board}.id`);
  const second = add('folders:create', 'Second inside', `$${board}.id`);
  add('folders:create', 'Lost', 'no-such-board');
  add('folders:update', `$${second}.id`, { name: 'Renamed', color: '#ff8800' });
  add('folders:update', `$${second}.id`, { parent_id: null, sort_order: 0 });
  add('folders:update', `$${second}.id`, { color: null });
  add('folders:update', 'nobody', { name: 'x' });
  add('images:update', i, { folder_id: `$${board}.id`, title: 'Naïve 名前 🎨', notes: "it's", source_url: 'https://example.com/?a=1&b=2' });
  add('images:update', j, { folder_id: `$${inner}.id` });
  add('images:update', j, { alt_text: '' });
  add('images:update', 'nobody', { title: 'x' });
  add('images:update', k, { folder_id: 'no-such-board' });
  add('folders:getAll');
  const tag = add('tags:create', 'zz new tag');
  add('tags:create', 'zz new tag', '#123456');
  const upper = add('tags:create', 'ZZ new tag', '#123456');
  for (const image of [i, j]) add('tags:addToImage', image, `$${tag}.id`);
  add('tags:addToImage', i, `$${tag}.id`);
  add('tags:addToImage', k, `$${upper}.id`);
  add('tags:addToImage', 'nobody', `$${upper}.id`);
  add('tags:getAll');
  add('tags:getForImage', i);
  add('tags:removeFromImage', i, `$${tag}.id`);
  add('tags:removeFromImage', i, `$${tag}.id`);
  add('images:trash', k);
  add('tags:getAll');
  add('tags:removeFromImage', k, `$${upper}.id`);
  add('images:trash', l); add('images:trash', 'nobody');
  add('images:query', { is_trashed: true }, 0, 0);
  add('images:getCounts');
  add('images:restore', l);
  add('images:delete', m); add('images:delete', 'nobody');
  add('folders:delete', `$${board}.id`);
  add('folders:getAll');
  add('images:getById', i); add('images:getById', j);
  add('images:restoreAll');
  add('images:trash', k); add('images:trash', l);
  add('images:emptyTrash');
  add('images:emptyTrash');
  add('test:colors', i, path.join(repo, 'resources/icon.iconset/icon_256x256.png'));
  add('test:markChanged', i); add('test:markChanged', 'nobody');
  const known = rows.tags.find((t) => rows.image_tags.some((l2) => l2.tag_id === t.id && l2.image_id !== m && l2.image_id !== k && l2.image_id !== l));
  if (known) add('tags:delete', known.id);
  add('test:claimDevice', 'machine-1'); add('test:claimDevice', 'machine-1'); add('test:claimDevice', '');
  add('similarity:save', { maxResults: 100 }); add('similarity:save', { similarityFloor: 'strict' }); add('similarity:save', { maxResults: 1 });
  add('similarity:save', { similarityFloor: null, maxResults: 0 }); add('similarity:save', { similarityFloor: 'broad', maxResults: 23 }); add('similarity:load');
  add('preferences:set', { emptyTrashAfterDays: 30 }); add('preferences:set', { emptyTrashAfterDays: 5 });
  add('preferences:set', { captureFolderId: 'abc', acceptCaptures: false, lastUpdateCheck: { at: 1798500000123, upToDate: true, latestVersion: null, error: null } });
  add('preferences:set', { captureFolderId: null, emptyTrashAfterDays: 7 }); add('preferences:get');
  return [...ops, ...everything];
}

/** Saved settings in shapes earlier versions left, or that no version would. */
async function oddSettings() {
  const shapes = [
    '{"minCosineEnabled":false,"minCosine":0.5}', '{"minCosineEnabled":true,"minCosine":0.42,"maxResults":20}', '{"minCosineEnabled":true,"minCosine":0.5}',
    '{"minCosineEnabled":true,"minCosine":0.7}', '{"minCosineEnabled":true}', '{"matchStrength":"low"}', '{"matchStrength":"medium","minCosineEnabled":false}', '{"matchStrength":"high","maxResults":"30"}',
    '{"similarityFloor":"high"}', '{"similarityFloor":"nonsense"}', '{"similarityFloor":null,"matchStrength":"high"}', '{"maxResults":0}', '{"maxResults":-5}', '{"maxResults":7.5}', '{"maxResults":1000}',
    '{"maxResults":null}', '{"maxResults":true}', '{"maxResults":"x"}', '{"maxResults":""}', '{}', 'null', '[]', '7', 'not json', '',
  ];
  const files = [
    '{"checkUpdatesOnLaunch":"no","emptyTrashAfterDays":31,"captureFolderId":5}', '{"emptyTrashAfterDays":90,"describeImports":false,"extra":1}', '{"emptyTrashAfterDays":"30"}',
    '{"lastUpdateCheck":{"at":"x"}}', '{"lastUpdateCheck":{"at":5,"upToDate":false,"latestVersion":"1.7.0","error":null}}', 'null', '[]', '', '{"acceptCaptures":false',
  ];
  const db = (dir, sql) => run('/usr/bin/sqlite3', [path.join(dir, 'library/library.db')], dir, sql);
  const base = copy(null, 'odd-base');
  await oldRun(base, []);
  const cases = [...shapes.map((v) => ['similarity', v]), ...files.map((v) => ['preferences', v])];
  const read = await Promise.all(cases.map(async ([kind, value], n) => {
    const dirs = [copy(base, `odd-${n}-old`), copy(base, `odd-${n}-rust`)];
    for (const dir of dirs) {
      if (kind === 'preferences') fs.writeFileSync(path.join(dir, 'preferences.json'), value);
      else await db(dir, `INSERT INTO settings (key, value) VALUES ('visual_similarity_prefs', '${value}');`);
    }
    const ops = kind === 'preferences' ? [['preferences:get']] : [['similarity:load'], ['similarity:save', { maxResults: 9 }], ['similarity:load']];
    const [a, b] = await Promise.all([oldRun(dirs[0], ops), rustRun(dirs[1], ops)]);
    return [value, differences(a, b)];
  }));
  const wrong = read.filter(([, d]) => d.length);
  if (wrong.length) failures++;
  console.log(`${wrong.length ? '✗' : '✓'} ${cases.length} odd saved settings are read the same way`);
  for (const [value, d] of wrong) console.log(`    ${value}${d.join('; ')}`);
}

try {
  execFileSync('cargo', ['build', '--release', '-q', '-p', 'muse-core', '--example', 'library'], { cwd: native, stdio: 'inherit' });
  await bundle(path.join(native, 'parity/old/library.ts'), old);

  const jobs = [both('a new library', null, everything), oddSettings()];
  const past = git('log', '--format=%h', '--', 'src/main/database/schema.ts').trim().split('\n').slice(1);
  for (const commit of past) jobs.push((async () => {
    const source = path.join(work, `schema-${commit}.ts`);
    fs.writeFileSync(source, git('show', `${commit}:src/main/database/schema.ts`));
    await bundle(source, source.replace('.ts', '.cjs'));
    const from = copy(null, `made-${commit}`);
    await run(electron, [old, 'make', source.replace('.ts', '.cjs')], from);
    await both(`a library from ${commit}`, from, everything);
  })());
  await Promise.all(jobs);

  const filled = copy(null, 'filled');
  await run(electron, [old, 'fill'], filled);
  for (const from of [filled, given].filter(Boolean)) {
    const { ops, rows } = await reading(from);
    const [, written] = await Promise.all([both(`reading ${path.basename(from)}`, from, ops), both(`changing ${path.basename(from)}`, from, changing(rows))]);
    // Taking turns: each carries on with what the other left.
    const [x, y] = await Promise.all([rustRun(written.a, everything), oldRun(written.b, everything)]);
    report('  then taking turns on one library', y, x, new Set());
  }
  console.log(failures ? `${failures} checks failed` : 'everything matches');
  process.exitCode = failures ? 1 : 0;
} catch (err) {
  console.error(err);
  process.exitCode = 1;
} finally {
  if (process.env.KEEP) console.log(work);
  else fs.rmSync(work, { recursive: true, force: true, maxRetries: 20, retryDelay: 100 });
}
