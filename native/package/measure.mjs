// Measures Muse Preview (`mac.mjs --preview`), which is the packaged app by another name, against the
// installed 1.6.0: how long each takes to open and to show its pictures, what memory it then uses, and
// its size. Both open on clones of the same library, in turn.
// Their windows show for a few seconds each time, and nothing should cover them.
//
//   node package/measure.mjs <folder with a library, such as Muse Preview's> [times]
import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { createRequire } from 'node:module';
import { fileURLToPath } from 'node:url';

const here = path.dirname(fileURLToPath(import.meta.url));
const native = path.dirname(here);
const sharp = createRequire(path.join(path.dirname(native), 'package.json'))('sharp');
const [from, times = '3'] = process.argv.slice(2);
const read = (command, ...args) => execFileSync(command, args, { encoding: 'utf-8', maxBuffer: 1 << 28, stdio: ['ignore', 'pipe', 'ignore'] }).trim();
if (['/Applications/Muse.app/Contents/MacOS/Muse', path.join(native, 'target/package')].some((p) => read('ps', '-axo', 'command=').split('\n').some((l) => l.startsWith(p)))) throw new Error('Quit Muse first.');
if (/IsLocked<\/key>\s*<true/.test(read('ioreg', '-n', 'Root', '-d1', '-a'))) throw new Error('Unlock the Mac first: nothing is drawn while it is locked.');
const work = fs.mkdtempSync(path.join(os.tmpdir(), 'muse-measure-'));
const windows = path.join(work, 'windows');
read('swiftc', '-O', path.join(here, 'windows.swift'), '-o', windows);

const apps = { '1.6.0': '/Applications/Muse.app', '2.0': path.join(native, 'target/package/Muse Preview.app') };
const rest = (ms) => new Promise((go) => { setTimeout(go, ms); });

/** The app and what it started, but not the AI engine, which is the same in both. */
function family(pid) {
  const all = read('ps', '-axo', 'pid=,ppid=,command=').split('\n').map((l) => l.trim().match(/^(\d+)\s+(\d+)\s+(.*)$/)).filter(Boolean);
  const found = [pid];
  for (const p of found) found.push(...all.filter((l) => Number(l[2]) === p && !l[3].includes('/ollama')).map((l) => Number(l[1])));
  return found;
}

/** Whether pictures fill the grid: how many different colours a small copy of it has. */
async function colours(shot) {
  const { width, height } = await sharp(shot).metadata();
  const area = { left: Math.round(width * 0.25), top: Math.round(height * 0.12), width: Math.round(width * 0.7), height: Math.round(height * 0.8) };
  const data = await sharp(shot).extract(area).resize(60, 40, { fit: 'fill' }).removeAlpha().raw().toBuffer();
  const seen = new Set();
  for (let i = 0; i < data.length; i += 3) seen.add(`${data[i] >> 4},${data[i + 1] >> 4},${data[i + 2] >> 4}`);
  return seen.size;
}

async function open(name, turn) {
  const data = path.join(work, `${name}-${turn}`);
  fs.mkdirSync(data);
  for (const part of ['library', 'Preferences', 'Local Storage']) if (fs.existsSync(path.join(from, part))) execFileSync('cp', ['-cR', path.join(from, part), data]);
  const quoted = (text) => `'${text.replaceAll("'", "''")}'`;
  // Its own files, and nothing going on but showing them.
  read('sqlite3', path.join(data, 'library/library.db'), `UPDATE images SET original_path = replace(original_path, ${quoted(from)}, ${quoted(data)}), thumbnail_path = replace(thumbnail_path, ${quoted(from)}, ${quoted(data)})`);
  fs.writeFileSync(path.join(data, 'preferences.json'), '{"checkUpdatesOnLaunch":false,"describeImports":false}');
  const began = Date.now();
  // As Finder does, so it comes to the front: macOS doesn't draw a window that's covered.
  read('open', '-n', '-a', apps[name], '--env', `MUSE_USER_DATA_DIR=${data}`);
  const program = path.join(apps[name], 'Contents/MacOS/Muse');
  const running = () => read('ps', '-axo', 'pid=,command=').split('\n').map((l) => l.trim()).filter((l) => l.endsWith(` ${program}`)).map((l) => parseInt(l, 10));
  let pid;
  for (let n = 0; n < 500 && !pid; n++) { [pid] = running(); if (!pid) await rest(10); }
  try {
    const [id, at] = read(windows, String(pid)).split(' ').map(Number);
    const shot = path.join(work, 'shot.png');
    let filled = null;
    while (filled === null && Date.now() - began < 20_000) {
      const taken = Date.now();
      // Too early for a picture of it.
      try { read('screencapture', '-x', '-o', `-l${id}`, shot); } catch { await rest(20); continue; }
      if (await colours(shot) > 60) filled = taken - began;
    }
    fs.copyFileSync(shot, path.join(os.tmpdir(), `muse-measure-${name}.png`));
    await rest(6000);
    const all = family(pid);
    const memory = all.reduce((sum, pid) => { const [, n, unit] = read('footprint', '-p', String(pid)).match(/Footprint: ([\d.]+) (KB|MB|GB)/i); return sum + n * { KB: 1 / 1024, MB: 1, GB: 1024 }[unit.toUpperCase()]; }, 0);
    return { window: at - began, filled, memory: Math.round(memory), programs: all.length };
  } finally {
    process.kill(pid, 'SIGTERM');
    for (let n = 0; n < 50 && running().includes(pid); n++) await rest(100);
    if (running().includes(pid)) process.kill(pid, 'SIGKILL');
    await rest(1000);
  }
}

try {
  const results = { '1.6.0': [], '2.0': [] };
  for (let turn = 0; turn < Number(times); turn++) for (const name of Object.keys(apps)) {
    const result = await open(name, turn);
    results[name].push(result);
    console.log(name, JSON.stringify(result));
  }
  const middle = (all) => all.sort((a, b) => a - b)[Math.floor(all.length / 2)];
  for (const [name, all] of Object.entries(results)) {
    const size = Number(read('du', '-sk', apps[name]).split('\t')[0]) / 1000;
    console.log(`${name}: window after ${middle(all.map((r) => r.window))} ms, pictures after ${middle(all.map((r) => r.filled ?? Infinity))} ms, ${middle(all.map((r) => r.memory))} MB in ${all[0].programs} programs, ${size.toFixed(0)} MB on disk`);
  }
} finally {
  fs.rmSync(work, { recursive: true, force: true });
}
