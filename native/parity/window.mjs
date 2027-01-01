// Does the same things to 1.6.0's window and the Rust one, both hidden, and puts their pictures side
// by side. Usage: node parity/window.mjs <folder of pictures> <folder for results> [scene]...
// Each result is 1.6.0, then Rust, then where they differ.
import { spawn, execFileSync } from 'node:child_process';
import fs from 'node:fs';
import http from 'node:http';
import net from 'node:net';
import path from 'node:path';
import readline from 'node:readline';
import { createHash } from 'node:crypto';
import { createRequire } from 'node:module';
import { pathToFileURL } from 'node:url';
import { bundle, copy, differences, dump, electron, environment, idsIn, native, old, problems, repo, report, rust, rustRun, withoutOurs, work } from './common.mjs';
import { change, number, serve, until, words, world } from './model.mjs';
import { drop, make } from './files.mjs';
import { scenes } from './scenes.mjs';

const require = createRequire(path.join(repo, 'package.json'));
const sharp = require('sharp');
const [pictures, out, ...only] = process.argv.slice(2).map((a, i) => (i < 2 ? path.resolve(a) : a));
fs.mkdirSync(out, { recursive: true });
const clock = Date.now();
const said = (what) => console.log(`${((Date.now() - clock) / 1000).toFixed(1)}s ${what}`);

// MARK: - 1.6.0, with its window hidden and no other Muse's ports

const app = path.join(work, 'app');
async function buildOld() {
  const { build } = await import(pathToFileURL(require.resolve('rolldown')));
  const hidden = {
    name: 'hidden',
    transform: (code, id) => (id.includes('/src/main/')
      ? code.replace('CAPTURE_PORT = 47821', 'CAPTURE_PORT = Number(process.env.MUSE_PORT ?? 1)').replace('OLLAMA_PORT = 11434', 'OLLAMA_PORT = Number(process.env.MUSE_OLLAMA_PORT)')
        .replace("titleBarStyle: 'default',", "titleBarStyle: 'default', show: false, paintWhenInitiallyHidden: true,")
        .replace(/const LATEST_RELEASE_URL\s*=\s*[^;]+;/, 'const LATEST_RELEASE_URL = process.env.MUSE_RELEASES;')
        // Installing would ask whoever is here for their password.
        .replace("execFile('osascript', ['-e', appleScript]", "execFile('/bin/sh', ['-c', 'sleep 2; printf \"The installer said no.\" >&2; exit 1']")
        .replace('contextIsolation: true,', 'contextIsolation: true, backgroundThrottling: false,')
      : null),
  };
  const external = ['electron', 'better-sqlite3', 'sqlite-vec', 'sharp', /^node-vibrant/, 'bonjour-service', 'archiver', 'extract-zip', 'chokidar', 'electron-squirrel-startup'];
  const define = { MAIN_WINDOW_VITE_DEV_SERVER_URL: 'undefined', MAIN_WINDOW_VITE_NAME: '"main_window"' };
  const main = (input, file) => build({ input: path.join(repo, input), platform: 'node', logLevel: 'warn', external, plugins: [hidden], transform: { define }, output: { file: path.join(app, 'build', file), format: 'cjs' } });
  const vite = await import(pathToFileURL(path.join(repo, 'node_modules/vite/dist/node/index.js')));
  await Promise.all([
    main('src/main/index.ts', 'main.cjs').then(() => {
      if (/osascript['"], *\[/.test(fs.readFileSync(path.join(app, 'build/main.cjs'), 'utf-8'))) throw new Error('1.6.0 could still install an update');
    }),
    main('src/preload/preload.ts', 'preload.js'),
    vite.build({ root: repo, configFile: path.join(repo, 'vite.renderer.config.ts'), base: './', logLevel: 'warn', build: { outDir: path.join(app, 'renderer/main_window'), emptyOutDir: true } }),
  ]);
  fs.copyFileSync(path.join(native, 'parity/old/window.cjs'), path.join(app, 'build/window.cjs'));
  fs.writeFileSync(path.join(app, 'package.json'), JSON.stringify({ name: 'Muse', productName: 'Muse', version: '1.6.0', main: 'build/window.cjs' }));
  fs.symlinkSync(path.join(repo, 'node_modules'), path.join(app, 'node_modules'));
  fs.symlinkSync(path.join(repo, 'browser-extension'), path.join(app, 'browser-extension'));
  fs.mkdirSync(path.join(app, 'resources'));
  fs.symlinkSync(path.join(repo, 'resources/ffmpeg'), path.join(app, 'resources/ffmpeg'));
}

// MARK: - A library with a little of everything

const pick = (n, k) => words[number(`${n}-${k}`) % words.length];
async function makeLibrary() {
  const dir = copy(null, 'window');
  const files = fs.readdirSync(pictures).filter((f) => /\.(jpe?g|png|webp|gif)$/i.test(f)).sort();
  // Few enough to import quickly, and more than fill the window.
  const chosen = files.filter((_, i) => i % Math.ceil(files.length / 70) === 0).map((f) => path.join(pictures, f));
  const clip = path.join(work, 'clip.mp4');
  execFileSync(path.join(repo, 'resources/ffmpeg/ffmpeg'), ['-v', 'error', '-f', 'lavfi', '-i', 'testsrc2=size=640x360:rate=30:duration=75', '-f', 'lavfi', '-i', 'sine=frequency=440:duration=75', '-shortest', '-pix_fmt', 'yuv420p', '-g', '30', clip]);
  const boards = ['Interfaces', 'Posters and a name far too long for the sidebar', 'Type', 'Empty'];
  const tags = [['blue', '#3b82f6'], ['poster', '#f97316'], ['typography', null], ['a tag with quite a long name indeed', '#22c55e']];
  const made = await rustRun(dir, [
    ['import', chosen], ['import', [clip]],
    // The same order every time, with the video first.
    ['test:sql', `UPDATE images SET imported_at = datetime('2026-03-04 05:06:07', '+' || (SELECT COUNT(*) FROM images b WHERE b.hash < images.hash) || ' minutes', CASE file_type WHEN 'mp4' THEN '+9 days' ELSE '+0 days' END)`],
    ...boards.map((b) => ['folders:create', b]),
    ...tags.map(([name, color]) => (color ? ['tags:create', name, color] : ['tags:create', name])),
    ['images:query', {}, 0],
  ], { TZ: 'UTC' });
  const failed = made.find((m) => m?.error);
  if (failed) throw new Error(JSON.stringify(failed));
  const values = made.map((m) => m?.ok ?? m?.value ?? m);
  const images = values.at(-1).images;
  const board = (n) => values[3 + n];
  const tag = (n) => values[3 + boards.length + n];
  await rustRun(dir, [
    ['folders:create', 'Inside', board(0).id],
    ...images.slice(3, 17).map((i) => ['images:update', i.id, { folder_id: board(0).id }]),
    ...images.slice(20, 25).map((i) => ['images:update', i.id, { folder_id: board(1).id }]),
    ...images.slice(0, 9).map((i) => ['tags:addToImage', i.id, tag(0).id]),
    ...images.slice(5, 12).map((i) => ['tags:addToImage', i.id, tag(1).id]),
    ...images.slice(30, 33).map((i) => ['images:trash', i.id]),
    // Captions with something in common, and vectors made from them, so there's something to find.
    ...images.flatMap((i, n) => [
      ['images:update', i.id, { alt_text: `A ${pick(n, 1)} ${pick(n, 2)} with ${pick(n, 3)}`, notes: `${pick(n, 4)} and ${pick(n, 5)}` }],
      ['ai:index', i.id, i.thumbnail_path],
    ]),
    // Nothing left to fill in or bring up to date while it's being compared.
    ['test:sql', 'UPDATE images SET captions_version = 2'], ['app:palettes'],
    ['preferences:set', { acceptCaptures: false, checkUpdatesOnLaunch: false, describeImports: false }],
  ]);
  return { dir, boards: boards.map((_, n) => board(n).id), images: images.length, known: idsIn(await dump(copy(dir, 'known'))) };
}

// MARK: - Both windows

function open(command, args, env) {
  const child = spawn(command, args, { env: { ...process.env, TMPDIR: path.join(env.MUSE_USER_DATA_DIR, 'tmp'), ...env }, stdio: ['pipe', 'pipe', 'pipe'] });
  const lines = readline.createInterface({ input: child.stdout })[Symbol.asyncIterator]();
  let errors = '';
  child.stderr.on('data', (d) => { errors += d; if (process.env.VERBOSE) process.stdout.write(d); });
  const hear = async () => {
    for (;;) {
      const { value, done } = await Promise.race([lines.next(), new Promise((_, fail) => { setTimeout(() => fail(new Error(`${path.basename(command)} doesn't answer: ${errors.slice(-1000)}`)), 40_000).unref(); })]);
      if (done) throw new Error(`${path.basename(command)} stopped: ${errors.slice(-3000)}`);
      if (value.startsWith('{"')) return JSON.parse(value);
    }
  };
  return {
    ready: hear(),
    ask: async (step) => {
      child.stdin.write(`${JSON.stringify(step)}\n`);
      const answer = await hear();
      if (step.do === 'script') console.log(answer.value);
      if (answer.error) throw new Error(`${path.basename(command)} ${JSON.stringify(step)}: ${answer.error}`);
      return answer.value;
    },
    close: () => new Promise((go) => { child.on('close', () => go(errors)); child.stdin.end('{"do":"quit"}\n'); setTimeout(() => child.kill('SIGKILL'), 5000).unref(); }),
  };
}

const nowhere = 'http://127.0.0.1:1';
const openOld = (dir, { ai, setup }, port = 1) => open(electron, [app], { MUSE_PORT: port, MUSE_USER_DATA_DIR: dir, ELECTRON_RUN_AS_NODE: undefined, MUSE_KEEP_SETUP: setup ? '1' : undefined, MUSE_RELEASES: `${web}/release`, MUSE_OLLAMA_PORT: new URL(ai ? environment.old.MUSE_OLLAMA : nowhere).port });
const openNew = (dir, { ai, setup }, port = 0) => open(path.join(native, 'target/release/muse'), [], { MUSE_USER_DATA_DIR: dir, MUSE_DRIVE: '1', MUSE_KEEP_SETUP: setup ? '1' : undefined, MUSE_RELEASES: `${web}/release`, MUSE_OLLAMA: ai ? environment.rust.MUSE_OLLAMA : nowhere, MUSE_RESOURCES: port ? resources : '/nowhere', MUSE_CAPTURE_PORT: port });

/** Pictures dropped together get their colours in whichever order they're worked out. */
const byPicture = ({ rows }) => {
  const at = new Map(rows.images.map((image, n) => [image.id, n]));
  return [...rows.image_colors].sort((a, b) => at.get(a.image_id) - at.get(b.image_id) || a.sort_order - b.sort_order);
};

/** How often something was written, which depends on what else was going on. */
const settled = (d) => ({ ...withoutOurs(d), rows: { ...withoutOurs(d).rows, image_colors: byPicture(d), sync_rows: d.rows.sync_rows.map((r) => ({ ...r, seq: 0 })), sync_state: [] } });

/** Side by side, but for where a video plays, which only the screen puts together, with how much of the picture differs by enough to see. */
async function compare(name, a, b) {
  const { width, height } = await sharp(a).metadata();
  const raw = async (file) => sharp(file).resize(width, height, { fit: 'fill' }).removeAlpha().raw().toBuffer();
  const whole = await sharp(a).composite([{ input: await sharp(b).resize(width, height, { fit: 'fill' }).png().toBuffer() }]).png().toBuffer();
  const [x, y] = await Promise.all([raw(a), raw(whole)]);
  const diff = Buffer.alloc(width * height * 3);
  let far = 0;
  for (let i = 0; i < x.length; i += 3) {
    const d = Math.max(Math.abs(x[i] - y[i]), Math.abs(x[i + 1] - y[i + 1]), Math.abs(x[i + 2] - y[i + 2]));
    if (d > 24) far++;
    diff[i] = Math.min(255, d * 3);
    diff[i + 1] = x[i + 1] >> 3;
    diff[i + 2] = x[i + 2] >> 3;
  }
  const rgb = { raw: { width, height, channels: 3 } };
  await sharp(diff, rgb).png().toFile(path.join(out, `${name}.diff.png`));
  said(`${name}: ${((far / (width * height)) * 100).toFixed(2)}% differs`);
}

/** Something else that both wrote about themselves. */
function same(what, files) {
  // macOS puts these in any app's Edit menu, and 1.6.0 can't see that it has.
  const theirs = /^(AutoFill|Start Dictation…|Emoji & Symbols|Muse$)/;
  const tidied = (menu) => (Array.isArray(menu) ? menu.filter((item, n) => !(n && theirs.test([item].flat()[0]))).map(tidied).filter((item, n, all) => item !== '-' || (n > 1 && n < all.length - 1)) : menu);
  const found = differences(...files.map((file) => { const about = JSON.parse(fs.readFileSync(file, 'utf-8')); return { ...about, menus: about.menus.map(tidied) }; }));
  if (found.length) problems.count++;
  said(`${found.length ? '✗' : '✓'} ${what}`);
  for (const f of found) console.log(`    ${f}`);
}

/** Tab led to the same things in the same order. Ours measures the inside of a border, and just the words of a field. */
function sameWay(what, files, covered = []) {
  const [a, b] = files.map((file) => JSON.parse(fs.readFileSync(file, 'utf-8')));
  const near = ([x, y, w, h], [x2, y2, w2, h2]) => Math.abs(y + h / 2 - y2 - h2 / 2) < 4 && Math.max(Math.abs(x - x2), Math.abs(x + w - x2 - w2)) < (h === h2 || Math.abs(w - w2) < 4 ? 4 : 40);
  const wrong = a.flatMap((place, n) => (covered.includes(n) || near(place, b[n]) ? [] : [`${n}: ${place.slice(0, 4).map(Math.round)} ${place[4]}, not ${b[n].map(Math.round)}`]));
  if (wrong.length) problems.count++;
  said(`${wrong.length ? '✗' : '✓'} ${what}: ${a.length} Tabs`);
  for (const w of wrong.slice(0, process.env.VERBOSE ? undefined : 8)) console.log(`    ${w}`);
}

const freePort = () => new Promise((done) => { const s = net.createServer().listen(0, '127.0.0.1', () => { const { port } = s.address(); s.close(() => done(port)); }); });
/** What came with Muse that a scene needs, and none of its AI. */
const resources = path.join(work, 'resources');
fs.mkdirSync(resources);
fs.symlinkSync(path.join(repo, 'browser-extension'), path.join(resources, 'browser-extension'));
const extension = [...createHash('sha256').update(Buffer.from(JSON.parse(fs.readFileSync(path.join(repo, 'browser-extension/manifest.json'), 'utf-8')).key, 'base64')).digest('hex').slice(0, 32)].map((c) => String.fromCharCode(97 + parseInt(c, 16))).join('');
/** As the extension sends a picture. */
const capture = async (port, { file, type, as }) => {
  const res = await fetch(`http://127.0.0.1:${port}/v1/capture?filename=${encodeURIComponent(as ?? path.basename(file))}`, { method: 'POST', body: fs.readFileSync(file), headers: { origin: `chrome-extension://${extension}`, 'x-muse-capture': '1', 'content-type': type } });
  return `${res.status} ${(await res.text()).replace(/[0-9a-f]{8}-[0-9a-f-]{27}/g, 'id')}`;
};

/** A library from before sync, alt text and most of what's kept about a picture. */
async function older(dir) {
  const { schema } = await dump(copy(dir, 'schema'));
  const drops = schema.filter((s) => s.type === 'trigger').map((s) => `DROP TRIGGER "${s.name}"`);
  const tables = schema.filter((s) => s.type === 'table' && /^sync_/.test(s.name)).map((s) => `DROP TABLE "${s.name}"`);
  const columns = ['captions_version', 'phash', 'alt_text', 'duration_ms', 'indexed_hue_strength_2', 'indexed_hue_bucket_2'].map((c) => `ALTER TABLE images DROP COLUMN ${c}`);
  return [['test:sql', [...drops, ...tables, ...columns].join(';')]];
}

/** What's stored beside the database. */
const stored = (dir) => ['originals', 'thumbnails'].flatMap((kind) => fs.readdirSync(path.join(dir, 'library', kind)).sort().map((name) => `${name} ${createHash('sha256').update(fs.readFileSync(path.join(dir, 'library', kind, name))).digest('hex').slice(0, 12)}`));

/** How 1.6.0 was left by whoever used it last. */
async function leave(scene, library) {
  const dir = copy(library.dir, `${scene.name}-before`);
  const side = openOld(dir, scene);
  await side.ready;
  for (const step of scene.before) await side.ask(step);
  await side.close();
  return dir;
}

async function play(scene, whole) {
  let library = whole;
  if (scene.empty) library = { dir: null, known: new Set() };
  if (scene.age) {
    const dir = copy(whole.dir, `${scene.name}-aged`);
    const ops = scene.age === 'older' ? await older(dir) : JSON.parse(JSON.stringify(scene.age).replaceAll('$BOARD', whole.boards[0]));
    // As though 2.0 had never seen it.
    const wrong = (await rustRun(dir, [...ops, ['test:sql', "DELETE FROM settings WHERE key = 'native_opened'"]])).find((a) => a?.threw);
    if (wrong) throw new Error(wrong.threw);
    fs.rmSync(path.join(dir, 'library/library-before-2.0.db'), { force: true });
    library = { ...whole, dir };
  }
  const left = scene.before && await leave(scene, library);
  // Its browser looks for some of this under the folder's own name, so 1.6.0 goes on in the same one.
  const [dirA, dirB] = [left ?? copy(library.dir, `${scene.name}-old`), copy(left ?? library.dir, `${scene.name}-new`)];
  if (left) for (const part of ['Local Storage', 'Preferences']) execFileSync('cp', ['-cR', path.join(left, part), dirB]);
  const ports = scene.captures ? [await freePort(), await freePort()] : [];
  for (const dir of [dirA, dirB]) {
    fs.mkdirSync(path.join(dir, 'tmp/Muse Drag/before'), { recursive: true });
    fs.writeFileSync(path.join(dir, 'tmp/Muse Drag/before/old.png'), 'x');
  }
  const sides = [openOld(dirA, scene, ports[0]), openNew(dirB, scene, ports[1])];
  const steps = JSON.parse(JSON.stringify(scene.steps).replaceAll('$PICTURES', pictures).replaceAll('$WEB', web).replaceAll('$MADE', made).replaceAll('"$DROPS"', drops.map((f) => JSON.stringify(f)).join()));
  try {
    const [a, b] = await Promise.all(sides.map((s) => s.ready));
    if (JSON.stringify(a.ready) !== JSON.stringify(b.ready)) said(`  the windows are ${a.ready} and ${b.ready}`);
    for (const step of steps) {
      if (step.world) {
        change(step.world);
      } else if (step.capture) {
        const [x, y] = await Promise.all(ports.map((port) => capture(port, step.capture)));
        if (x !== y) problems.count++;
        said(`${x === y ? '✓' : '✗'} captured ${path.basename(step.capture.file)}: ${x === y ? x : `${x} and ${y}`}`);
      } else if (step.about) {
        const files = ['old', 'new'].map((side) => path.join(out, `${step.about}.${side}.json`));
        await Promise.all(sides.map((s, i) => s.ask({ do: 'about', to: files[i] })));
        same(step.about, files);
      } else if (step.tabs) {
        const files = ['old', 'new'].map((side) => path.join(out, `${step.tabs}.${side}.json`));
        await Promise.all(sides.map((s, i) => s.ask({ do: 'tabs', times: step.times, back: !!step.back, to: files[i] })));
        sameWay(step.tabs, files, step.covered);
      } else if (step.moves) {
        // 1.6.0's cards are always still.
        const [x, y] = step.at;
        const seen = [];
        for (const n of step.once ? [1] : [1, 2, 3]) {
          const file = path.join(out, `${step.moves}-${n}.new.png`);
          await sides[1].ask({ do: 'shot', to: file });
          seen.push(await sharp(file).ensureAlpha().extract({ left: (x - 90) * 2, top: (y - 60) * 2, width: 360, height: 240 }).raw().toBuffer());
          if (n < 3 && !step.once) await sides[1].ask({ do: 'wait', ms: 350 });
        }
        // The system draws a video, through a hole.
        const is = seen.every((s) => s[3] < 255) ? 'video' : seen.some((s) => !s.equals(seen[0])) ? 'picture' : 'still';
        if (is !== step.as) problems.count++;
        said(`${is === step.as ? '✓' : '✗'} ${step.moves}: ${is}`);
      } else if (step.shot) {
        const files = ['old', 'new'].map((side) => path.join(out, `${step.shot}.${side}.png`));
        await Promise.all(sides.map((s, i) => s.ask({ do: 'shot', to: files[i] })));
        await compare(step.shot, ...files);
      } else {
        const mine = [step.old ?? step, step.new ?? step];
        await Promise.all(sides.map((s, i) => (mine[i].do ? s.ask(mine[i]) : null)));
      }
    }
  } finally {
    const [, errors] = await Promise.all(sides.map((s) => s.close()));
    const own = errors.split('\n').filter((l) => /panicked|^\[error\]/.test(l));
    if (own.length) said(`  Rust said: ${own.join('\n')}`);
  }
  // Whatever was done, the libraries have to have come out the same.
  const [a, b] = await Promise.all([dump(dirA), dump(dirB)]);
  if (scene.keep) for (const [side, d] of [['old', a], ['new', b]]) fs.writeFileSync(path.join(out, `${scene.name}.${side}.json`), JSON.stringify(d, null, 1));
  report(`${scene.name}: library`, settled(a), settled(b), library.known);
  const [e, f] = [stored(dirA), stored(dirB)];
  if (JSON.stringify(e) !== JSON.stringify(f)) { problems.count++; said(`✗ ${scene.name}: files ${differences(e, f)}`); }
  // 1.6.0's are in the Mac's own temporary folder, wherever it's told to look.
  for (const dir of [dirB]) if (fs.existsSync(path.join(dir, 'tmp/Muse Drag/before'))) { problems.count++; said(`✗ ${scene.name}: old copies to drag were left in ${path.basename(dir)}`); }
  if (scene.age && !fs.existsSync(path.join(dirB, 'library/library-before-2.0.db'))) { problems.count++; said(`✗ ${scene.name}: the library wasn't backed up`); }
  const [c, d] = [dirA, dirB].map((dir) => {
    const file = path.join(dir, 'preferences.json');
    const { lastUpdateCheck: check, ...prefs } = fs.existsSync(file) ? JSON.parse(fs.readFileSync(file, 'utf-8')) : {};
    return { ...prefs, check: check && { ...check, at: 0 } };
  });
  if (JSON.stringify(c) !== JSON.stringify(d)) { problems.count++; said(`✗ ${scene.name}: preferences ${JSON.stringify(c)} and ${JSON.stringify(d)}`); }
}

/** A few kinds of file the pictures given may not have. */
const made = path.join(work, 'made');
fs.mkdirSync(made);
fs.writeFileSync(path.join(made, 'drawing.svg'), '<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24"><rect width="24" height="24" fill="#fde68a"/><circle cx="12" cy="12" r="9" fill="none" stroke="#1d4ed8" stroke-width="1.5"/><path d="M7 14l5-7 5 7z" fill="#be185d"/></svg>');

/** Everything `files.mjs` makes, if a scene wants it. */
let drops = [];

fs.writeFileSync(path.join(made, 'words.txt'), 'only words');
fs.copyFileSync(path.join(native, 'spike/tests/red-then-blue.mp4'), path.join(made, 'film.mp4'));
execFileSync(path.join(repo, 'resources/ffmpeg/ffmpeg'), ['-v', 'error', '-f', 'lavfi', '-i', 'testsrc2=size=900x600', '-frames:v', '1', path.join(made, 'flat.bmp')]);
await sharp({ create: { width: 300, height: 200, channels: 3, background: '#0ea5e9' } }).avif().toFile(path.join(made, 'odd.avif'));
const PACKAGE = 9 * 1024 * 1024;
/** A site with a picture, and with a new Muse or whatever else `world.release` says. */
const site = http.createServer(async (req, res) => {
  if (req.url === '/release') {
    await until('release');
    if (world.release === 500) return res.writeHead(500).end();
    const pkg = { name: 'Muse-Installer-9.1.0-arm64.pkg', size: PACKAGE, browser_download_url: `${web}/pkg` };
    return res.writeHead(200, { 'content-type': 'application/json' }).end(JSON.stringify({ draft: false, assets: [{ ...pkg, ...world.release?.asset }], tag_name: 'v0.1', ...world.release }));
  }
  if (req.url === '/pkg') {
    // Part of it, and then whatever the scene says.
    res.writeHead(200, { 'content-length': PACKAGE });
    res.write(Buffer.alloc(world.package * 1024 * 1024));
    const end = await until('packageEnds');
    if (end === 'cut') return res.destroy();
    return res.end(Buffer.alloc(PACKAGE - world.package * 1024 * 1024));
  }
  const first = fs.readdirSync(pictures).filter((f) => /\.png$/i.test(f)).sort()[0];
  res.writeHead(200, { 'content-type': 'image/png' }).end(fs.readFileSync(path.join(pictures, first)));
});
await new Promise((ready) => site.listen(0, '127.0.0.1', ready));
site.unref();
const web = `http://127.0.0.1:${site.address().port}`;

try {
  if (!fs.existsSync(rust)) throw new Error('first: cargo build --release --example library');
  const wanted = scenes.filter((s) => !only.length || only.includes(s.name));
  if (JSON.stringify(wanted).includes('$DROPS')) drops = (await make()).map((name) => path.join(drop, name));
  await Promise.all([serve('old'), serve('rust'), bundle(path.join(native, 'parity/old/library.ts'), old)]);
  const [, library] = await Promise.all([buildOld(), makeLibrary()]);
  said(`ready, with ${library.images} items`);
  // Two at a time, so neither side drops frames for want of the processor.
  const [together, alone] = [wanted.filter((s) => !s.alone), wanted.filter((s) => s.alone)];
  const next = async (from) => { for (let s; (s = from.shift());) await play(s, library).catch((e) => { said(`${s.name} failed: ${e.message}`); process.exitCode = 1; }); };
  await Promise.all([next(together), next(together)]);
  // These change what the others would be told.
  await next(alone);
  if (problems.count) process.exitCode = 1;
} finally {
  fs.rmSync(work, { recursive: true, force: true });
}
