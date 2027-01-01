// Builds the Windows app, and its installer. To be run on Windows, which for now is GitHub's
// (`.github/workflows/native-windows.yml`).
//
//   node package/windows.mjs --parts    only fetches what comes with Muse, into target/parts
//   node package/windows.mjs            target/package/Muse, and target/package/Muse-Installer-<version>-x64.exe
//   node package/windows.mjs --quick    the same from an everyday build, and squeezed less
//
// Nothing is signed, so Windows warns whoever installs it. Needs Inno Setup 6.
import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const TARGET = 'x86_64-pc-windows-msvc';
/** Pinned, each with its checksum: change both together. */
const PARTS = {
  // The libvips that 1.6.0's `sharp` would have on Windows, and the same version as the Mac app's.
  libvips: {
    version: '8.17.3',
    url: 'https://registry.npmjs.org/@img/sharp-win32-x64/-/sharp-win32-x64-0.34.5.tgz',
    integrity: '+29YMsqY2/9eFEiW93eqWnuLcWcufowXewwSNIT6UwZdUUCrM3oFjMWH/Z6/TMmb4hlFenmfAVbpWeup2jryCw==',
    wanted: { 'package/lib/libvips-42.dll': 'libvips-42.dll', 'package/README.md': 'README.md' },
  },
  // Built with `--enable-gpl --enable-version3` and without `--enable-nonfree`, which is what lets
  // Muse pass it on. `scripts/fetch-ffmpeg.mjs` says more.
  ffmpeg: {
    version: '9.0.1',
    url: 'https://github.com/GyanD/codexffmpeg/releases/download/9.0.1/ffmpeg-9.0.1-essentials_build.zip',
    sha256: 'fec81ae03971d9dd4be3ebe02e263bd2ec1d789483f931bdba5f5715e65da2e9',
    wanted: { 'ffmpeg-9.0.1-essentials_build/bin/ffmpeg.exe': 'ffmpeg.exe' },
  },
};

const native = path.dirname(path.dirname(fileURLToPath(import.meta.url)));
const repo = path.dirname(native);
const flags = new Set(process.argv.slice(2));
const [parts, quick] = ['--parts', '--quick'].map((f) => flags.delete(f));
if (flags.size) throw new Error(`unknown: ${[...flags].join(' ')}`);
const fetched = path.join(native, 'target/parts');
const out = path.join(native, 'target/package');
const app = path.join(out, 'Muse');
const show = (command, args, options = {}) => execFileSync(command, args, { cwd: native, stdio: 'inherit', ...options });
const read = (command, args, options = {}) => execFileSync(command, args, { cwd: native, encoding: 'utf-8', maxBuffer: 1 << 28, ...options });
const clock = Date.now();
const say = (what) => console.log(`[package] ${((Date.now() - clock) / 1000).toFixed(0)}s ${what}`);

async function fetchPart(name) {
  const part = PARTS[name];
  const dir = path.join(fetched, `${name}-${part.version}`);
  if (fs.existsSync(path.join(dir, '.complete'))) return;
  const response = await fetch(part.url);
  if (!response.ok) throw new Error(`${part.url}: ${response.status}`);
  const file = Buffer.from(await response.arrayBuffer());
  const right = part.integrity
    ? createHash('sha512').update(file).digest('base64') === part.integrity
    : createHash('sha256').update(file).digest('hex') === part.sha256;
  if (!right) throw new Error(`${part.url} isn't what was expected`);
  fs.rmSync(dir, { recursive: true, force: true });
  fs.mkdirSync(path.join(dir, 'whole'), { recursive: true });
  const archive = path.join(dir, path.basename(part.url));
  fs.writeFileSync(archive, file);
  // Windows' own, which reads both kinds. Git brings another that doesn't.
  const tar = process.platform === 'win32' ? path.join(process.env.SystemRoot, 'System32/tar.exe') : 'tar';
  show(tar, ['-xf', archive, '-C', path.join(dir, 'whole'), ...Object.keys(part.wanted)]);
  for (const [from, to] of Object.entries(part.wanted)) fs.renameSync(path.join(dir, 'whole', from), path.join(dir, to));
  fs.rmSync(path.join(dir, 'whole'), { recursive: true });
  fs.rmSync(archive);
  fs.writeFileSync(path.join(dir, '.complete'), '');
  say(`fetched ${name} ${part.version}`);
}
const part = (name, file) => path.join(fetched, `${name}-${PARTS[name].version}`, file);

/** Whose work this is built from, and on what terms. */
function licences(metadata) {
  const used = new Set(read('cargo', ['tree', '--locked', '-p', 'muse', '-e', 'normal', '--target', TARGET, '--prefix', 'none', '--format', '{p}']).split(/\r?\n/).filter(Boolean).map((line) => line.split(' ').slice(0, 2).join(' ')));
  const said = new Map();
  for (const p of metadata.packages.filter((p) => p.source && used.has(`${p.name} v${p.version}`))) {
    const dir = path.dirname(p.manifest_path);
    const files = fs.readdirSync(dir).filter((f) => /^(licen[cs]e|copying|notice|copyright)/i.test(f) && fs.statSync(path.join(dir, f)).isFile());
    const text = files.map((f) => fs.readFileSync(path.join(dir, f), 'utf-8').trim()).join('\n\n') || `Under the terms of ${p.license}.`;
    said.set(text, [...(said.get(text) ?? []), `${p.name} ${p.version} (${p.license ?? 'see below'})`]);
  }
  return [
    fs.readFileSync(path.join(repo, 'LICENSE'), 'utf-8').trim(),
    `Muse comes with ffmpeg ${PARTS.ffmpeg.version}, GNU General Public License 3, https://ffmpeg.org, built by https://www.gyan.dev/ffmpeg/builds\n\nIt downloads Ollama, MIT Licence, https://github.com/ollama/ollama`,
    fs.readFileSync(part('libvips', 'README.md'), 'utf-8').trim(),
    ...[...said].map(([text, names]) => `${names.join('\n')}\n\n${text}`),
  ].join(`\n\n${'-'.repeat(80)}\n\n`).replace(/\r?\n/g, '\r\n');
}

function inno() {
  const places = [process.env['ProgramFiles(x86)'], process.env.ProgramFiles, process.env.LOCALAPPDATA && path.join(process.env.LOCALAPPDATA, 'Programs')];
  const found = places.filter(Boolean).map((dir) => path.join(dir, 'Inno Setup 6/ISCC.exe')).find((file) => fs.existsSync(file));
  if (!found) throw new Error('Inno Setup 6 is missing. Get it from https://jrsoftware.org/isdl.php.');
  return found;
}

await Promise.all(Object.keys(PARTS).map(fetchPart));
if (parts) process.exit();
if (process.platform !== 'win32') throw new Error('The rest has to be done on Windows.');
// Without the key the extension gets a random ID, and Muse refuses what it sends.
if (typeof JSON.parse(fs.readFileSync(path.join(repo, 'browser-extension/manifest.json'), 'utf-8')).key !== 'string') {
  throw new Error('browser-extension/manifest.json has no "key", so its ID would not be fixed.');
}
if (read(part('ffmpeg', 'ffmpeg.exe'), ['-hide_banner', '-buildconf']).includes('--enable-nonfree')) throw new Error('This ffmpeg may not be passed on.');

const metadata = JSON.parse(read('cargo', ['metadata', '--locked', '--format-version', '1', '--filter-platform', TARGET], { stdio: ['ignore', 'pipe', 'inherit'] }));
const { version } = metadata.packages.find((p) => p.name === 'muse');
const profile = quick ? 'release' : 'dist';
show('cargo', ['build', '--locked', '-p', 'muse', '--profile', profile]);
say('built');

fs.rmSync(app, { recursive: true, force: true });
fs.mkdirSync(path.join(app, 'resources/ffmpeg'), { recursive: true });
const put = (from, to) => fs.cpSync(from, path.join(app, to), { recursive: true });
put(path.join(native, 'target', profile, 'muse.exe'), 'Muse.exe');
put(part('libvips', 'libvips-42.dll'), 'libvips-42.dll');
put(part('ffmpeg', 'ffmpeg.exe'), 'resources/ffmpeg/ffmpeg.exe');
put(path.join(repo, 'browser-extension'), 'resources/browser-extension');
fs.writeFileSync(path.join(app, 'resources/Licenses.txt'), licences(metadata));
say('assembled');

show(inno(), ['/Qp', `/DVersion=${version}`, `/DApp=${app}`, `/DOut=${out}`, ...(quick ? ['/DQuick'] : []), path.join(native, 'package/muse.iss')]);
const installer = path.join(out, `Muse-Installer-${version}-x64.exe`);
const sum = createHash('sha256').update(fs.readFileSync(installer)).digest('hex');
say(`${installer}, ${(fs.statSync(installer).size / 1e6).toFixed(0)} MB, SHA-256 ${sum}`);
