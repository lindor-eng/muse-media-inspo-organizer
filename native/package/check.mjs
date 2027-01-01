// Checks what `package/mac.mjs` built: that everything's in it, and that it works from inside the app,
// signed, where macOS is stricter than while developing. Runs `mac.mjs --driver`'s copy with its window
// hidden and a library of its own, but the real AI engine and models.
//
//   node package/check.mjs [folder with ollama-models]    the real Muse's models by default
import { execFileSync, spawn } from 'node:child_process';
import fs from 'node:fs';
import http from 'node:http';
import net from 'node:net';
import os from 'node:os';
import path from 'node:path';
import readline from 'node:readline';
import { fileURLToPath } from 'node:url';

const native = path.dirname(path.dirname(fileURLToPath(import.meta.url)));
const repo = path.dirname(native);
const built = path.join(native, 'target/package');
const models = path.join(process.argv[2] ?? path.join(os.homedir(), 'Library/Application Support/Muse'), 'ollama-models');
const read = (command, ...args) => execFileSync(command, args, { encoding: 'utf-8', maxBuffer: 1 << 28, stdio: ['ignore', 'pipe', 'pipe'] });
const clock = Date.now();
let wrong = 0;
const check = (what, right, detail = '') => {
  if (!right) wrong++;
  console.log(`${((Date.now() - clock) / 1000).toFixed(1)}s ${right ? '✓' : '✗'} ${what}${detail ? `: ${detail}` : ''}`);
};

// MARK: - What's in it

const app = path.join(built, 'Muse.app');
const files = (dir) => fs.readdirSync(dir, { recursive: true }).filter((f) => !f.endsWith('.DS_Store')).sort();
for (const [from, to] of [['resources/ollama', 'ollama'], ['resources/ffmpeg', 'ffmpeg'], ['browser-extension', 'browser-extension']]) {
  const [a, b] = [files(path.join(repo, from)), files(path.join(app, 'Contents/Resources', to))];
  check(`all of ${to}`, a.length > 0 && a.join() === b.join(), `${b.length} files`);
}
const about = JSON.parse(read('plutil', '-convert', 'json', '-o', '-', path.join(app, 'Contents/Info.plist')));
check('its identity', about.CFBundleIdentifier === 'com.electron.muse' && about.CFBundleName === 'Muse' && about.CFBundleExecutable === 'Muse', about.CFBundleShortVersionString);
check('what it says about the local network', about.NSBonjourServices?.[0] === '_muse-sync._tcp' && about.NSLocalNetworkUsageDescription?.startsWith('Muse looks for Muse'));
read('codesign', '--verify', '--deep', '--strict', app);
check('signed', true);
const other = path.join(built, 'Muse Preview.app');
if (fs.existsSync(other)) {
  const { CFBundleIdentifier: id, CFBundleName: name } = JSON.parse(read('plutil', '-convert', 'json', '-o', '-', path.join(other, 'Contents/Info.plist')));
  check('the preview goes by another name', id === 'com.electron.muse.preview' && name === 'Muse Preview');
}
for (const pkg of fs.readdirSync(built).filter((f) => f.endsWith('.pkg'))) {
  const work = fs.mkdtempSync(path.join(os.tmpdir(), 'muse-pkg-'));
  read('pkgutil', '--expand', path.join(built, pkg), path.join(work, 'pkg'));
  const info = read('cat', ...fs.readdirSync(path.join(work, 'pkg')).filter((f) => f.endsWith('.pkg')).map((f) => path.join(work, 'pkg', f, 'PackageInfo')));
  check(`${pkg} only ever goes in Applications`, info.includes('install-location="/Applications"') && info.includes('<relocate/>') && info.includes('identifier="com.electron.muse"'));
  fs.rmSync(work, { recursive: true });
}

// MARK: - Running it

const free = (port) => new Promise((go) => { const s = net.connect(port, '127.0.0.1', () => { s.destroy(); go(false); }).on('error', () => go(true)); });
for (const port of [47821, 11434]) {
  if (!await free(port)) { console.error(`Something is using port ${port}. Quit Muse and Ollama first.`); process.exit(1); }
}
const work = fs.mkdtempSync(path.join(os.tmpdir(), 'muse-check-'));
const data = path.join(work, 'data');
fs.mkdirSync(data);
const checking = (on) => fs.writeFileSync(path.join(data, 'preferences.json'), JSON.stringify({ checkUpdatesOnLaunch: on }));
checking(true);
/** Says there's a new Muse, and when it was asked. */
const asked = [];
const site = http.createServer((_, res) => {
  asked.push(Date.now());
  const name = 'Muse-Installer-9.1.0-arm64.pkg';
  res.writeHead(200, { 'content-type': 'application/json' }).end(JSON.stringify({ draft: false, tag_name: 'v9.1.0', body: 'New.', assets: [{ name, size: 9, browser_download_url: `http://127.0.0.1:1/${name}` }] }));
});
await new Promise((go) => { site.listen(0, '127.0.0.1', go); });
site.unref();
const releases = `http://127.0.0.1:${site.address().port}`;
execFileSync('cp', ['-cR', models, data]);

const ffmpeg = path.join(repo, 'resources/ffmpeg/ffmpeg');
const draw = (file, ...how) => { const to = path.join(work, file); execFileSync(ffmpeg, ['-v', 'error', '-f', 'lavfi', ...how, to]); return to; };
const still = (file, colours) => draw(file, '-i', `gradients=size=640x400:c0=${colours[0]}:c1=${colours[1]}:duration=1:rate=1`, '-frames:v', '1');
const svg = path.join(work, 'drawing.svg');
fs.writeFileSync(svg, '<svg xmlns="http://www.w3.org/2000/svg" width="400" height="300"><rect width="400" height="300" fill="#fde047"/><circle cx="200" cy="150" r="90" fill="#dc2626"/><text x="140" y="290" font-size="30">Red sun</text></svg>');
const gifs = draw('moving.gif', '-i', 'testsrc2=size=320x200:rate=5:duration=1');
// The video and one still come first, so they're described first.
const pictures = [draw('clip.mp4', '-i', 'testsrc2=size=640x360:rate=30:duration=4', '-pix_fmt', 'yuv420p'), still('a.jpg', ['red', 'blue']), still('b.png', ['green', 'white']), still('c.webp', ['orange', 'black']), still('d.tiff', ['purple', 'yellow']), still('e.bmp', ['cyan', 'pink']), gifs, svg];

const program = path.join(built, 'driver/Muse.app/Contents/MacOS/Muse');
// As some programs that unpack apps leave them.
const programs = ['ollama/ollama', 'ollama/llama-server', 'ffmpeg/ffmpeg'].map((f) => path.join(built, 'driver/Muse.app/Contents/Resources', f));
for (const file of programs) fs.chmodSync(file, 0o644);
const muse = spawn(program, [], { env: { ...process.env, MUSE_USER_DATA_DIR: data, MUSE_DRIVE: '1', MUSE_RELEASES: releases }, stdio: ['pipe', 'pipe', 'pipe'] });
const opened = Date.now();
let errors = '';
muse.stderr.on('data', (d) => { errors += d; });
const ended = new Promise((go) => { muse.on('close', go); });
const lines = readline.createInterface({ input: muse.stdout })[Symbol.asyncIterator]();
const hear = async () => { for (;;) { const { value, done } = await lines.next(); if (done) throw new Error(`Muse stopped: ${errors}`); if (value.startsWith('{"')) return JSON.parse(value); } };
const ask = async (step) => { muse.stdin.write(`${JSON.stringify(step)}\n`); const a = await hear(); if (a.error) throw new Error(a.error); return a.value; };
const sql = (text) => read('sqlite3', '-readonly', '-cmd', '.timeout 5000', path.join(data, 'library/library.db'), text).trim();
const until = async (what, seconds, test) => { const end = Date.now() + seconds * 1000; while (Date.now() < end) { try { const found = await test(); if (found) return found; } catch { /* not yet */ } await new Promise((go) => { setTimeout(go, 200); }); } return null; };
const engine = () => read('ps', '-axo', 'pid,ppid,command').split('\n').filter((l) => l.includes(path.join(built, 'driver/Muse.app/Contents/Resources/ollama')));

try {
  await hear();
  const shown = Date.now();
  check('opens', true);
  check('puts the browser extension beside the library', await until('extension', 10, () => files(path.join(data, 'browser-extension')).join() === files(path.join(repo, 'browser-extension')).join()));
  check('listens for the extension', await until('port', 10, async () => !await free(47821)));
  const version = await until('engine', 60, async () => (await (await fetch('http://127.0.0.1:11434/api/version')).json()).version);
  check('starts its own AI engine', version && engine().some((l) => l.trim().split(/\s+/)[1] === String(muse.pid)), version ?? errors);
  await ask({ do: 'drop', x: 800, y: 500, files: pictures });
  check('takes every kind of picture, and video', await until('import', 30, () => sql('SELECT COUNT(*) FROM images') === String(pictures.length)), sql('SELECT group_concat(file_type) FROM images'));
  const thumbnails = sql('SELECT thumbnail_path FROM images').split('\n').filter((f) => f && fs.existsSync(f));
  // 1.6.0 can't make one for a BMP either.
  check('makes thumbnails of all but the BMP', thumbnails.length === pictures.length - 1, `${thumbnails.length}`);
  check('lets its programs run again', programs.every((file) => fs.statSync(file).mode & 0o100));
  check('reads how long the video is', sql("SELECT duration_ms FROM images WHERE file_type = 'mp4'") === '4000');
  if (process.env.MUSE_SHOT) {
    // Hidden, it only draws when asked, and asks for the pictures then.
    for (const ms of [2000, 0]) { await ask({ do: 'shot', to: process.env.MUSE_SHOT }); await ask({ do: 'wait', ms }); }
  }
  await until('update', 16, () => asked.length);
  check('looks for an update once, 12 seconds in', asked.length === 1 && asked[0] - opened >= 12_000 && asked[0] - shown < 12_500, asked.map((at) => `${at - opened} ms after it was started, ${at - shown} after it was ready`).join());
  await ask({ do: 'wait', ms: 500 });
  if (process.env.MUSE_SHOT) await ask({ do: 'shot', to: process.env.MUSE_SHOT.replace(/(\.\w+)?$/, '-update$1') });
  check('remembers what it found', JSON.parse(fs.readFileSync(path.join(data, 'preferences.json'), 'utf-8')).lastUpdateCheck !== undefined, JSON.stringify(JSON.parse(fs.readFileSync(path.join(data, 'preferences.json'), 'utf-8')).lastUpdateCheck));
  const described = await until('captions', 100, () => Number(sql("SELECT COUNT(DISTINCT file_type) FROM images JOIN image_embeddings_rowids ON image_embeddings_rowids.id = images.id WHERE file_type IN ('jpg', 'mp4')")) === 2);
  check('describes a picture and a video, and learns to find them', described, sql("SELECT title || ' (' || file_type || ')' FROM images WHERE alt_text IS NOT NULL LIMIT 3").replaceAll('\n', ', '));
} finally {
  muse.stdin.write('{"do":"quit"}\n');
  const late = setTimeout(() => muse.kill('SIGKILL'), 8000);
  const code = await ended;
  clearTimeout(late);
  check('quits', code === 0, `${code}`);
  check('takes the engine with it', await until('engine gone', 10, () => engine().length === 0));
  // As `kill` and some programs that install things do.
  checking(false);
  const before = asked.length;
  const again = spawn(program, [], { env: { ...process.env, MUSE_USER_DATA_DIR: data, MUSE_DRIVE: '1', MUSE_RELEASES: releases }, stdio: ['pipe', 'ignore', 'ignore'] });
  const over = new Promise((go) => { again.on('close', go); });
  await until('engine', 30, async () => (await fetch('http://127.0.0.1:11434/api/version')).ok);
  const had = engine().length;
  await new Promise((go) => { setTimeout(go, 13_500); });
  check("doesn't look when that's switched off", asked.length === before);
  again.kill('SIGTERM');
  const forced = setTimeout(() => again.kill('SIGKILL'), 8000);
  const stopped = await over;
  clearTimeout(forced);
  check('quits properly when told to by another program', had > 0 && stopped === 0 && await until('engine gone', 10, () => engine().length === 0));
  if (errors) console.log(errors.trim().replace(/^/gm, '    '));
  fs.rmSync(work, { recursive: true, force: true });
}
console.log(wrong ? `${wrong} wrong` : 'all right');
process.exitCode = wrong ? 1 : 0;
