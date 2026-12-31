// Scrolls 2.0 and the installed 1.6.0 through the same 10,000 pictures, on screen, and counts the frames.
// Two windows show for about a minute each. Nothing should cover them, and the mouse should stay still.
//
//   cargo build --release -p muse --features driver
//   node package/scroll.mjs <folder with a library, such as Muse Preview's> [--hidden]
//
// The library is only read. `--hidden` checks that 2.0 opens it, without showing or measuring anything.
import { execFileSync, spawn } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import readline from 'node:readline';
import { fileURLToPath } from 'node:url';

const native = path.dirname(path.dirname(fileURLToPath(import.meta.url)));
const from = process.argv[2];
const hidden = process.argv.includes('--hidden');
const COUNT = 10_000;
/** Points a second, and for how long: a brisk read, and a hard flick. */
const RUNS = [['brisk', 2000, 12_000], ['fast', 8000, 12_000]];
const read = (command, ...args) => execFileSync(command, args, { encoding: 'utf-8', maxBuffer: 1 << 28, stdio: ['ignore', 'pipe', 'ignore'] }).trim();
const rest = (ms) => new Promise((go) => { setTimeout(go, ms); });
if (!hidden) {
  const running = read('ps', '-axo', 'command=').split('\n');
  if (['/Applications/Muse.app/Contents/MacOS/Muse', path.join(native, 'target/package')].some((p) => running.some((l) => l.startsWith(p)))) throw new Error('Quit Muse first.');
  if (/IsLocked<\/key>\s*<true/.test(read('ioreg', '-n', 'Root', '-d1', '-a'))) throw new Error('Unlock the Mac first: nothing is drawn while it is locked.');
}
const work = fs.mkdtempSync(path.join(os.tmpdir(), 'muse-scroll-'));

/** As many pictures as asked for, from the few there are. Each has a thumbnail file of its own, so none is ready because another was shown. */
function many(data) {
  fs.mkdirSync(path.join(data, 'library/thumbnails'), { recursive: true });
  const db = path.join(data, 'library/library.db');
  read('sqlite3', '-readonly', path.join(from, 'library/library.db'), `VACUUM INTO '${db.replaceAll("'", "''")}'`);
  const sql = (text) => execFileSync('sqlite3', [db], { input: text, encoding: 'utf-8' }).trim();
  const columns = sql("SELECT name FROM pragma_table_info('images')").split('\n');
  const real = sql("SELECT id || '|' || thumbnail_path FROM images WHERE thumbnail_path IS NOT NULL AND is_trashed = 0 ORDER BY id").split('\n').map((l) => l.split('|'));
  const own = { id: (n) => `'scroll-${n}'`, hash: (n) => `'scroll-${n}'`, thumbnail_path: (n) => `'${thumbnail(n)}'`, original_path: (n) => `'${thumbnail(n)}'`, folder_id: () => 'NULL', imported_at: (n) => `datetime('2026-01-01', '-${n} minutes')` };
  const thumbnail = (n) => path.join(data, 'library/thumbnails', `scroll-${n}${path.extname(real[n % real.length][1])}`);
  const lines = ['BEGIN;', 'UPDATE sync_state SET applying = 1;'];
  for (let n = 0; n < COUNT; n++) {
    const [id, file] = real[n % real.length];
    fs.copyFileSync(file, thumbnail(n), fs.constants.COPYFILE_FICLONE);
    lines.push(`INSERT INTO images (${columns.join()}) SELECT ${columns.map((c) => own[c]?.(n) ?? c).join()} FROM images WHERE id = '${id}';`);
  }
  lines.push("DELETE FROM images WHERE id NOT LIKE 'scroll-%';", 'UPDATE sync_state SET applying = 0;', 'COMMIT;');
  sql(lines.join('\n'));
  fs.writeFileSync(path.join(data, 'preferences.json'), '{"checkUpdatesOnLaunch":false,"describeImports":false,"acceptCaptures":false}');
}

function summary(name, run, frames) {
  // The first half second is getting going.
  const kept = frames.filter(([ms]) => ms > 500);
  const gaps = kept.slice(1).map(([ms], n) => ms - kept[n][0]).sort((a, b) => a - b);
  const at = (part) => gaps[Math.min(gaps.length - 1, Math.floor(gaps.length * part))].toFixed(1);
  const total = gaps.reduce((a, b) => a + b, 0);
  const [cards, blank] = [1, 2].map((i) => kept.reduce((sum, f) => sum + (f[i] ?? 0), 0));
  console.log(`${name} ${run}: ${((gaps.length / total) * 1000).toFixed(1)} fps, median ${at(0.5)} ms, slowest 5% ${at(0.95)}, slowest 1% ${at(0.99)}, worst ${at(1)}${cards ? `, ${((blank / cards) * 100).toFixed(1)}% of cards without their picture` : ''}`);
}
const memory = (pid) => {
  const all = read('ps', '-axo', 'pid=,ppid=,command=').split('\n').map((l) => l.trim().match(/^(\d+)\s+(\d+)\s+(.*)$/)).filter(Boolean);
  const found = [pid];
  for (const p of found) found.push(...all.filter((l) => Number(l[2]) === p && !l[3].includes('/ollama')).map((l) => Number(l[1])));
  return Math.round(found.reduce((sum, p) => { const [, n, unit] = read('footprint', '-p', String(p)).match(/Footprint: ([\d.]+) (KB|MB|GB)/i); return sum + n * { KB: 1 / 1024, MB: 1, GB: 1024 }[unit.toUpperCase()]; }, 0));
};
const gone = (child) => new Promise((go) => { child.on('exit', go); setTimeout(() => child.kill('SIGKILL'), 6000).unref(); });

async function ours(data) {
  const child = spawn(path.join(native, 'target/release/muse'), [], { stdio: ['pipe', 'pipe', 'inherit'], env: { ...process.env, MUSE_USER_DATA_DIR: data, MUSE_DRIVE: hidden ? '1' : 'show', MUSE_RELEASES: 'http://127.0.0.1:1', MUSE_OLLAMA: 'http://127.0.0.1:1', MUSE_RESOURCES: '/nowhere', MUSE_CAPTURE_PORT: '0', RUST_LOG: 'error' } });
  const lines = readline.createInterface({ input: child.stdout })[Symbol.asyncIterator]();
  const hear = async () => { for (;;) { const { value, done } = await lines.next(); if (done) throw new Error('it stopped'); if (value.startsWith('{"')) return JSON.parse(value); } };
  const ask = async (step) => { child.stdin.write(`${JSON.stringify(step)}\n`); const answer = await hear(); if (answer.error) throw new Error(answer.error); };
  await hear();
  await ask({ do: 'move', x: 700, y: 20 });
  await ask({ do: 'shot', to: path.join(os.tmpdir(), 'muse-scroll-2.0.png') });
  if (!hidden) await rest(15_000);
  if (!hidden) for (const [run, speed, ms] of RUNS) {
    const to = path.join(work, 'frames.json');
    await ask({ do: 'glide', x: 700, y: 400, speed, ms, to });
    summary('2.0', run, JSON.parse(fs.readFileSync(to, 'utf-8')));
  }
  await ask({ do: 'shot', to: path.join(os.tmpdir(), 'muse-scroll-2.0-after.png') });
  console.log(`2.0: ${memory(child.pid)} MB`);
  child.stdin.end('{"do":"quit"}\n');
  await gone(child);
}

/** The installed one, through what Chromium has for debugging. */
async function theirs(data) {
  const child = spawn('/Applications/Muse.app/Contents/MacOS/Muse', ['--remote-debugging-port=9377'], { stdio: 'ignore', env: { ...process.env, MUSE_USER_DATA_DIR: data } });
  try {
    let page;
    for (let n = 0; n < 100 && !page; n++) { await rest(200); page = await fetch('http://127.0.0.1:9377/json').then((r) => r.json()).then((all) => all.find((p) => p.type === 'page')).catch(() => null); }
    const socket = new WebSocket(page.webSocketDebuggerUrl);
    await new Promise((go) => { socket.onopen = go; });
    let id = 0;
    const ask = (method, params) => new Promise((go, fail) => {
      const mine = ++id;
      const hear = ({ data: text }) => { const said = JSON.parse(text); if (said.id !== mine) return; socket.removeEventListener('message', hear); if (said.error || said.result.exceptionDetails) fail(new Error(JSON.stringify(said))); else go(said.result); };
      socket.addEventListener('message', hear);
      socket.send(JSON.stringify({ id: mine, method, params }));
    });
    const run = async (code) => (await ask('Runtime.evaluate', { expression: code, awaitPromise: true, returnByValue: true })).result.value;
    const shot = async (name) => fs.writeFileSync(path.join(os.tmpdir(), name), Buffer.from((await ask('Page.captureScreenshot', { format: 'png' })).data, 'base64'));
    await rest(6000);
    // The offer to download its AI models is in the way, and blurs what's behind it.
    console.log('1.6.0 shows:', await run("(() => { const all = [...document.querySelectorAll('.fixed button')]; const skip = all.find((b) => /skip|later|not now|close|cancel/i.test(b.textContent + b.title)); skip?.click(); return `${all.map((b) => b.textContent.trim()).join(' / ') || 'no dialog'}; ${document.querySelectorAll('[data-grid-canvas] img').length} pictures`; })()"));
    // It has jobs of its own 5, 8 and 10 seconds after launch.
    await rest(9000);
    await ask('Page.bringToFront');
    await shot('muse-scroll-1.6.0.png');
    await rest(1000);
    for (const [name, speed, ms] of RUNS) {
      // Asking the page anything more while it scrolls slows it down.
      const frames = await run(`new Promise((go) => {
        const grid = document.querySelector('[data-grid-canvas]'); const seen = []; const began = performance.now(); let top = grid.scrollTop;
        const next = (now) => {
          const ms = now - began; const since = seen.length ? ms - seen.at(-1)[0] : 0; seen.push([ms]);
          if (ms >= ${ms}) return go(seen);
          top += ${speed} * since / 1000; grid.scrollTop = top; requestAnimationFrame(next);
        };
        requestAnimationFrame(next);
      })`);
      summary('1.6.0', name, frames);
    }
    await shot('muse-scroll-1.6.0-after.png');
    console.log(`1.6.0: ${memory(child.pid)} MB`);
    socket.close();
  } finally {
    child.kill('SIGTERM');
    await gone(child);
  }
}

try {
  const [a, b] = [path.join(work, 'a'), path.join(work, 'b')];
  many(a);
  console.log(`made ${COUNT} pictures`);
  if (!hidden) { many(b); await theirs(b); }
  await ours(a);
} finally {
  fs.rmSync(work, { recursive: true, force: true });
}
