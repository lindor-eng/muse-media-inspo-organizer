// What the comparisons share: running 1.6.0's own code and the Rust core on copies of a library, and
// telling real differences from ids and times that are new each run.
import { spawn, execFileSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { createRequire } from 'node:module';
import { fileURLToPath, pathToFileURL } from 'node:url';

export const native = path.dirname(path.dirname(fileURLToPath(import.meta.url)));
export const repo = path.dirname(native);
const require = createRequire(path.join(repo, 'package.json'));
export const work = fs.mkdtempSync(path.join(os.tmpdir(), 'muse-parity-'));
export const old = path.join(work, 'library.cjs');
export const rust = path.join(native, 'target/release/examples/library');
const started = Date.now();
export const problems = { count: 0 };
/** More for each side's environment. */
export const environment = { old: {}, rust: {} };

export const git = (...args) => execFileSync('git', args, { cwd: repo, encoding: 'utf-8' });

export async function bundle(input, file, plugins = []) {
  const { build } = await import(pathToFileURL(require.resolve('rolldown')));
  await build({
    input, platform: 'node', logLevel: 'warn',
    external: ['better-sqlite3', 'sqlite-vec', 'sharp', /^node-vibrant/, 'bonjour-service'],
    // A Muse that's running has the real port, and Electron won't say its resources are elsewhere.
    plugins: [{ name: 'elsewhere', transform: (code, id) => (id.includes('/src/main/') ? code.replace('CAPTURE_PORT = 47821', 'CAPTURE_PORT = Number(process.env.MUSE_PORT ?? 1)').replaceAll('process.resourcesPath', 'process.env.MUSE_RESOURCES') : null) }, ...plugins],
    resolve: { alias: { electron: path.join(native, 'parity/old/electron.ts') } },
    output: { file, format: 'cjs' },
  });
}

let spare = 6;
const waiting = [];
/** At most six programs at a time. */
export async function run(...what) {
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
  // Each has its own temporary folder, so what's left in it can be compared.
  const TMPDIR = path.join(dir, 'tmp');
  fs.mkdirSync(TMPDIR, { recursive: true });
  return new Promise((done, fail) => {
    const child = spawn(command, args, {
      timeout: 60_000,
      env: { ...process.env, ELECTRON_RUN_AS_NODE: '1', NODE_PATH: path.join(repo, 'node_modules'), MUSE_USER_DATA_DIR: dir, MUSE_REPO: repo, TMPDIR, ...env },
    });
    let out = '', err = '';
    // Whole characters, wherever the pieces are cut.
    child.stdout.setEncoding('utf-8');
    child.stdout.on('data', (d) => { out += d; });
    child.stderr.on('data', (d) => { err += d; });
    child.on('close', (code) => (code ? fail(new Error(`${path.basename(command)} ${args.join(' ')}: ${err || code}`)) : done(out)));
    child.stdin.end(input);
  });
}
/** Itself, rather than the script that starts it, so stopping it stops it. */
export const electron = require('electron');
let answers = 0;
async function ask(what, dir, input, env) {
  const file = path.join(work, `answer-${++answers}.json`);
  await run(electron, [old, what], dir, input, { MUSE_OUT: file, ...environment.old, ...env });
  return JSON.parse(fs.readFileSync(file, 'utf-8').replaceAll(dir, 'DIR'));
}
export const oldRun = (dir, ops, env) => ask('run', dir, JSON.stringify(ops), env);
export const rustRun = async (dir, ops, env) => JSON.parse((await run(rust, [dir], dir, JSON.stringify(ops), { ...environment.rust, ...env })).replaceAll(dir, 'DIR'));
export const dump = (dir) => ask('dump', dir);

/** Copies only the library and preferences, sharing the files' blocks. */
export function copy(from, name) {
  const dir = path.join(work, name);
  fs.mkdirSync(dir, { recursive: true });
  if (from) for (const part of ['library', 'preferences.json']) {
    if (fs.existsSync(path.join(from, part))) execFileSync('cp', ['-cR', path.join(from, part), dir]);
  }
  return dir;
}

/** Boards with the same `sort_order` come in order of id, which is random for new ones. */
function byName(list, known) {
  const where = (x) => (x ? `${where(list.find((y) => y.id === x.parent_id))}/${x.name}` : '');
  const boards = list.length && list.every((x) => x?.name && 'sort_order' in x);
  const made = boards && list.some((x) => x.id.length === 36 && !known.has(x.id));
  return made ? [...list].sort((a, b) => a.sort_order - b.sort_order || (where(a) < where(b) ? -1 : 1)) : list;
}

/** New ids are random and new times are now, so number the first, in an order both sides share, and
    blank the second. */
export function tidy(value, known) {
  const names = new Map();
  const walk = (v, key) => {
    if (typeof v === 'string') {
      if (/^\d{4}-\d\d-\d\d[ T]\d\d:\d\d:\d\d(\.\d{3}Z)?$/.test(v) && Date.parse(`${v.slice(0, 19).replace(' ', 'T')}Z`) >= started - 2000) return 'now';
      // Reasons from the system or the runtime read differently; that there was one is what matters.
      if (key === 'error' && /^\w*Error: /.test(v)) return 'an error';
      return v.replace(/[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[0-9a-f]{4}-[0-9a-f]{12}|\b[0-9a-f]{32}\b/g, (id) => {
        if (known.has(id)) return id;
        if (!names.has(id)) names.set(id, `new#${names.size + 1}`);
        return names.get(id);
      });
    }
    if (typeof v === 'boolean') return Number(v);
    if ((key === 'version' || key === 'at') && v >= started - 2000) return 'now';
    if (v?.type === 'Buffer') return Buffer.from(v.data).toString('hex');
    if (key === 'phash' && Array.isArray(v)) return Buffer.from(v).toString('hex');
    if (Array.isArray(v)) return byName(v, known).map((x) => walk(x));
    if (v && typeof v === 'object') return Object.fromEntries(Object.entries(v).sort(([a], [b]) => (a < b ? -1 : 1)).map(([k, x]) => [k, walk(x, k)]));
    return v;
  };
  return walk(value);
}

export const near = (a, b) => typeof a === 'number' && typeof b === 'number' && Math.abs(a - b) < 1e-9;

export function differences(a, b, at = '', found = []) {
  if (found.length > 5 || a === b || near(a, b)) return found;
  if (a && b && typeof a === 'object' && typeof b === 'object' && Array.isArray(a) === Array.isArray(b)) {
    for (const k of new Set([...Object.keys(a), ...Object.keys(b)])) differences(a[k] ?? null, b[k] ?? null, `${at}.${k}`, found);
  } else found.push(`${at}: 1.6.0 ${JSON.stringify(a)?.slice(0, 160)}, Rust ${JSON.stringify(b)?.slice(0, 160)}`);
  return found;
}

export function report(what, a, b, known, note = '') {
  const found = differences(tidy(a, known), tidy(b, known));
  if (found.length) problems.count++;
  console.log(`${found.length ? '✗' : '✓'} ${what}${note}`);
  for (const f of found) console.log(`    ${f}`);
}

export const withoutOurs = (d) => ({ ...d, rows: { ...d.rows, settings: d.rows.settings.filter((s) => s.key !== 'native_opened') } });
export const idsIn = (d) => new Set(JSON.stringify(d).match(/[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[0-9a-f]{4}-[0-9a-f]{12}|\b[0-9a-f]{32}\b/g));

/** Both do `ops` to copies of `from`; answers, databases and preferences must match. `env` is more for
    each side's environment, and `meanwhile` goes on beside them, given both folders. */
export async function both(what, from, ops, { env = {}, meanwhile } = {}) {
  const name = what.replace(/\W+/g, '-');
  const [a, b] = [copy(from, `${name}-old`), copy(from, `${name}-rust`)];
  const before = from ? await dump(copy(from, `${name}-before`)) : {};
  const known = from ? idsIn(before) : new Set();
  const [x, y] = await Promise.all([oldRun(a, ops, env.old), rustRun(b, ops, env.rust), meanwhile?.(a, b)]);
  const threw = (v) => v.map((r) => (r?.threw ? 'threw' : r));
  if (process.env.VERBOSE) x.forEach((r, i) => { if (r?.threw || y[i]?.threw) console.log(`    1.6.0: ${r?.threw}\n    Rust:  ${y[i]?.threw}`); });
  x.forEach((r, i) => { if (/never finished/.test(r?.threw)) console.log(`  1.6.0 never finishes ${JSON.stringify(ops[i]).replaceAll(work, '')}`); });
  const missing = [...x, ...y].filter((r) => /no such thing|doesn't do this/.test(r?.threw));
  if (missing.length) { problems.count++; console.log(`✗ ${what}: ${missing[0].threw}`); }
  if (ops.length) {
    const found = ops.flatMap((op, i) => differences(tidy(threw(x)[i], known), tidy(threw(y)[i], known)).map((f) => `${JSON.stringify(op).slice(0, 90)}${f}`));
    // Ids are numbered per answer here; that they line up between answers is checked together below.
    const together = found.length ? [] : differences(tidy(threw(x), known), tidy(threw(y), known));
    if (found.length + together.length) problems.count++;
    console.log(`${found.length + together.length ? '✗' : '✓'} ${what}: ${ops.length} answers, ${x.filter((r) => r?.threw).length} of them refusals`);
    for (const f of [...found, ...together].slice(0, 8)) console.log(`    ${f}`);
  }
  // 1.6.0's own reading of both, which also shows it opens what the Rust one wrote.
  const [da, db] = await Promise.all([dump(a), dump(b)]);
  const rows = Object.values(da.rows).reduce((n, r) => n + r.length, 0);
  report(`${what}: database`, da, withoutOurs(db), known, `, ${rows} rows, ${da.schema.length} tables, indexes and triggers`);
  const prefs = (dir) => { try { return fs.readFileSync(path.join(dir, 'preferences.json'), 'utf-8').replace(/"at": (\d{13})\b/, (at, ms) => (ms >= started ? '"at": now' : at)).replace(/[0-9a-f]{8}-[0-9a-f-]{27}/g, (id) => (known.has(id) ? id : 'new')); } catch { return null; } };
  if (prefs(a) !== prefs(b)) { problems.count++; console.log(`✗ ${what}: preferences.json\n${prefs(a)}\n${prefs(b)}`); }
  return { a, b };
}

/** Builds both sides, does the checks, says how it went and tidies up. */
export async function compare(checks) {
  setTimeout(() => { console.error('gave up after 90 seconds'); process.exit(1); }, 90_000).unref();
  try {
    execFileSync('cargo', ['build', '--release', '-q', '-p', 'muse-core', '--example', 'library'], { cwd: native, stdio: 'inherit' });
    await bundle(path.join(native, 'parity/old/library.ts'), old);
    await checks();
    console.log(problems.count ? `${problems.count} checks failed` : 'everything matches');
    process.exitCode = problems.count ? 1 : 0;
  } catch (err) {
    console.error(err);
    process.exitCode = 1;
  } finally {
    if (process.env.KEEP) console.log(work);
    else fs.rmSync(work, { recursive: true, force: true, maxRetries: 20, retryDelay: 100 });
  }
}
