// Builds the Mac app, and the installer 1.6.0's updater looks for.
//
//   node package/mac.mjs            target/package/Muse.app and Muse-Installer-<version>-arm64.pkg,
//                                   signed, notarized and stapled
//   node package/mac.mjs --preview  target/package/Muse Preview.app, to try beside the real Muse: it
//                                   has its own library, settings and keychain item, and no installer
//
// `--skip-notarize` signs without sending it to Apple; the file name then says so. Signing needs both
// Developer ID certificates in the keychain, and notarizing the `muse-notary` profile, as 1.6.0 did
// (`forge.config.ts`). `--driver` is for the checks: a script can use it, so it never becomes a release.
import { execFile, execFileSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { promisify } from 'node:util';
import { fileURLToPath } from 'node:url';

const APP_IDENTITY = 'Developer ID Application: Brian Lin (ANU6XZL47Z)';
const INSTALLER_IDENTITY = 'Developer ID Installer: Brian Lin (ANU6XZL47Z)';
const NOTARY_PROFILE = process.env.MUSE_NOTARY_PROFILE || 'muse-notary';
/** What Chromium speaks. With these, macOS shows its own panels and menus in the language it did for 1.6.0. */
const LANGUAGES = 'af am ar bg bn ca cs da de el en en_GB es es_419 et fa fi fil fr gu he hi hr hu id it ja kn ko lt lv ml mr ms nb nl pl pt_BR pt_PT ro ru sk sl sr sv sw ta te th tr uk ur vi zh_CN zh_TW'.split(' ');
const VIPS = 'node_modules/@img/sharp-libvips-darwin-arm64';

const native = path.dirname(path.dirname(fileURLToPath(import.meta.url)));
const repo = path.dirname(native);
const flags = new Set(process.argv.slice(2));
const [preview, driver, skipNotarize] = ['--preview', '--driver', '--skip-notarize'].map((f) => flags.delete(f));
if (flags.size) throw new Error(`unknown: ${[...flags].join(' ')}`);
const installer = !preview && !driver;
const name = preview ? 'Muse Preview' : 'Muse';

const run = promisify(execFile);
const show = (command, args, options = {}) => execFileSync(command, args, { cwd: native, stdio: 'inherit', ...options });
const read = (command, args, options = {}) => execFileSync(command, args, { cwd: native, encoding: 'utf-8', maxBuffer: 1 << 28, ...options });
const clock = Date.now();
const say = (what) => console.log(`[package] ${((Date.now() - clock) / 1000).toFixed(0)}s ${what}`);

const metadata = JSON.parse(read('cargo', ['metadata', '--locked', '--format-version', '1', '--filter-platform', 'aarch64-apple-darwin'], { stdio: ['ignore', 'pipe', 'inherit'] }));
const muse = metadata.packages.find((p) => p.name === 'muse');
/** macOS wants only numbers. */
const version = muse.version.split('-')[0];

/** `MUSE_PACKAGE_TO` keeps a new one apart from one that's open. */
const out = process.env.MUSE_PACKAGE_TO ?? path.join(native, 'target/package', driver ? 'driver' : '');
const app = path.join(out, `${name}.app`);
const contents = path.join(app, 'Contents');
const resources = path.join(contents, 'Resources');

// MARK: - Everything that goes in it

/** Says what's missing here rather than leaving it to whoever installs it: 1.4.3 went out without its engine. */
function check() {
  const needed = [
    ...['ollama', 'llama-server', 'llama-quantize', 'mlx_metal_v3', 'mlx_metal_v4'].map((f) => [`resources/ollama/${f}`, 'npm run fetch:ollama']),
    ['resources/ffmpeg/ffmpeg', 'npm run fetch:ffmpeg'],
    [`${VIPS}/lib`, 'npm install'],
    ['resources/icon.icns', 'git checkout resources'],
  ];
  for (const [file, how] of needed) {
    if (!fs.existsSync(path.join(repo, file))) throw new Error(`${file} is missing. Run \`${how}\` first.`);
  }
  // Without the key the extension gets a random ID, and Muse refuses what it sends.
  if (typeof JSON.parse(fs.readFileSync(path.join(repo, 'browser-extension/manifest.json'), 'utf-8')).key !== 'string') {
    throw new Error('browser-extension/manifest.json has no "key", so its ID would not be fixed.');
  }
}

const information = {
  CFBundleDisplayName: name,
  CFBundleExecutable: 'Muse',
  CFBundleIconFile: 'icon.icns',
  CFBundleIdentifier: preview ? 'com.electron.muse.preview' : 'com.electron.muse',
  CFBundleInfoDictionaryVersion: '6.0',
  // Muse's folder in Application Support, and its item in the keychain, are named after this.
  CFBundleName: name,
  CFBundlePackageType: 'APPL',
  CFBundleShortVersionString: version,
  CFBundleVersion: version,
  LSApplicationCategoryType: 'public.app-category.developer-tools',
  LSMinimumSystemVersion: '12.0',
  // Sync finds other Macs over Bonjour; macOS asks once, showing this.
  NSBonjourServices: ['_muse-sync._tcp'],
  NSHighResolutionCapable: true,
  NSLocalNetworkUsageDescription: 'Muse looks for Muse on your other Macs so it can keep your libraries in sync.',
  NSPrincipalClass: 'NSApplication',
  NSQuitAlwaysKeepsWindows: false,
  NSRequiresAquaSystemAppearance: false,
  NSSupportsAutomaticGraphicsSwitching: true,
};

/** Whose work this is built from, and on what terms. */
function licences() {
  const used = new Set(read('cargo', ['tree', '--locked', '-p', 'muse', '-e', 'normal', '--target', 'aarch64-apple-darwin', '--prefix', 'none', '--format', '{p}']).split('\n').filter(Boolean).map((line) => line.split(' ').slice(0, 2).join(' ')));
  const said = new Map();
  for (const p of metadata.packages.filter((p) => p.source && used.has(`${p.name} v${p.version}`))) {
    const dir = path.dirname(p.manifest_path);
    const files = fs.readdirSync(dir).filter((f) => /^(licen[cs]e|copying|notice|copyright)/i.test(f) && fs.statSync(path.join(dir, f)).isFile());
    const text = files.map((f) => fs.readFileSync(path.join(dir, f), 'utf-8').trim()).join('\n\n') || `Under the terms of ${p.license}.`;
    said.set(text, [...(said.get(text) ?? []), `${p.name} ${p.version} (${p.license ?? 'see below'})`]);
  }
  const line = '-'.repeat(80);
  return [
    fs.readFileSync(path.join(repo, 'LICENSE'), 'utf-8').trim(),
    `Muse comes with these programs:\n\nOllama ${fs.readFileSync(path.join(repo, 'resources/ollama/.version'), 'utf-8').trim()}, MIT Licence, https://github.com/ollama/ollama\nffmpeg ${fs.readFileSync(path.join(repo, 'resources/ffmpeg/.version'), 'utf-8').trim()}, GNU General Public License 3, https://ffmpeg.org`,
    fs.readFileSync(path.join(repo, VIPS, 'README.md'), 'utf-8').trim(),
    ...[...said].map(([text, names]) => `${names.join('\n')}\n\n${text}`),
  ].join(`\n\n${line}\n\n`);
}

function assemble() {
  fs.rmSync(app, { recursive: true, force: true });
  for (const dir of ['MacOS', 'Frameworks', 'Resources']) fs.mkdirSync(path.join(contents, dir), { recursive: true });
  const put = (from, to) => execFileSync('cp', ['-cR', path.join(repo, from), path.join(contents, to)]);
  put(path.join('native/target', driver ? 'release' : 'dist', 'muse'), 'MacOS/Muse');
  for (const file of fs.readdirSync(path.join(repo, VIPS, 'lib')).filter((f) => f.endsWith('.dylib'))) put(`${VIPS}/lib/${file}`, `Frameworks/${file}`);
  // The engine is a folder of programs that need each other. Alone, `ollama` answers but can't run a model.
  put('resources/ollama', 'Resources/ollama');
  put('resources/ffmpeg', 'Resources/ffmpeg');
  put('browser-extension', 'Resources/browser-extension');
  put('resources/icon.icns', 'Resources/icon.icns');
  for (const language of LANGUAGES) fs.mkdirSync(path.join(resources, `${language}.lproj`));
  fs.writeFileSync(path.join(resources, 'Licenses.txt'), licences());
  fs.writeFileSync(path.join(contents, 'PkgInfo'), 'APPL????');
  fs.writeFileSync(path.join(contents, 'Info.plist'), read('plutil', ['-convert', 'xml1', '-o', '-', '-'], { input: JSON.stringify(information) }));
  execFileSync('xattr', ['-cr', app]);
}

// MARK: - Signing

/** Programs and libraries, by how they start. */
function isCode(file) {
  const start = Buffer.alloc(4);
  const open = fs.openSync(file, 'r');
  fs.readSync(open, start, 0, 4, 0);
  fs.closeSync(open);
  return ['cffaedfe', 'cafebabe', 'cafebabf'].includes(start.toString('hex'));
}

/** Everything inside first, since signing the app seals what's in it. No entitlements: nothing here needs one. */
async function sign() {
  const files = fs.readdirSync(contents, { recursive: true, withFileTypes: true })
    .filter((f) => f.isFile()).map((f) => path.join(f.parentPath, f.name))
    .filter((f) => f !== path.join(contents, 'MacOS/Muse') && isCode(f));
  const with_ = ['--force', '--options', 'runtime', installer ? '--timestamp' : '--timestamp=none', '--sign', APP_IDENTITY];
  const groups = Array.from({ length: 4 }, (_, i) => files.filter((_, n) => n % 4 === i));
  await Promise.all(groups.map((group) => run('codesign', [...with_, ...group])));
  await run('codesign', [...with_, app]);
  show('codesign', ['--verify', '--deep', '--strict', app]);
  // What it's linked to has to be on every Mac.
  const theirs = read('otool', ['-L', path.join(contents, 'MacOS/Muse')]).split('\n').slice(1).map((l) => l.trim().split(' ')[0]).filter((l) => l && !/^\/(System|usr)\/[Ll]ib/.test(l));
  if (theirs.length) throw new Error(`Muse needs ${theirs.join(', ')}, which other Macs don't have.`);
  say(`signed ${files.length + 1} programs and libraries`);
}

// MARK: - The installer

function buildInstaller() {
  // Not to be taken for the real thing until Apple has accepted it.
  const unfinished = path.join(out, `Muse-Installer-${muse.version}-arm64-unnotarized.pkg`);
  const finished = path.join(out, `Muse-Installer-${muse.version}-arm64.pkg`);
  const root = fs.mkdtempSync(path.join(out, 'root-'));
  try {
    execFileSync('cp', ['-cR', app, root]);
    const parts = path.join(root, '../component.plist');
    // Otherwise the installer looks for another Muse.app anywhere on the Mac, such as one just built
    // here, and updates that instead of the one in Applications.
    fs.writeFileSync(parts, read('plutil', ['-convert', 'xml1', '-o', '-', '-'], { input: JSON.stringify([{ RootRelativeBundlePath: 'Muse.app', BundleIsRelocatable: false, BundleIsVersionChecked: true, BundleHasStrictIdentifier: true, BundleOverwriteAction: 'upgrade' }]) }));
    const component = path.join(out, 'Muse-component.pkg');
    show('pkgbuild', ['--quiet', '--root', root, '--component-plist', parts, '--identifier', information.CFBundleIdentifier, '--version', version, '--install-location', '/Applications', component]);
    show('productbuild', ['--quiet', '--sign', INSTALLER_IDENTITY, '--timestamp', '--package', component, unfinished]);
    fs.rmSync(component);
    fs.rmSync(parts);
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
  say(`built ${path.basename(unfinished)}, ${(fs.statSync(unfinished).size / 1e6).toFixed(0)} MB`);
  if (skipNotarize) return unfinished;

  // It exits with 0 even when Apple says no, so what it says is what counts.
  const { id, status } = JSON.parse(read('xcrun', ['notarytool', 'submit', unfinished, '--keychain-profile', NOTARY_PROFILE, '--wait', '--output-format', 'json'], { stdio: ['ignore', 'pipe', 'inherit'] }));
  if (status !== 'Accepted') {
    show('xcrun', ['notarytool', 'log', id, '--keychain-profile', NOTARY_PROFILE]);
    throw new Error(`Apple's answer was "${status}" (submission ${id}); its reasons are above.`);
  }
  show('xcrun', ['stapler', 'staple', '--quiet', unfinished]);
  fs.renameSync(unfinished, finished);
  show('spctl', ['--assess', '--verbose', '--type', 'install', finished]);
  say(`Apple accepted it (submission ${id})`);
  return finished;
}

for (const what of ['ollama', 'ffmpeg']) show('node', [`scripts/fetch-${what}.mjs`], { cwd: repo });
check();
show('cargo', ['build', '--locked', '-p', 'muse', ...(driver ? ['--release', '--features', 'driver'] : ['--profile', 'dist'])]);
say('built');
fs.mkdirSync(out, { recursive: true });
assemble();
await sign();
say(`${app}, ${(Number(read('du', ['-sk', app]).split('\t')[0]) / 1000).toFixed(0)} MB`);
if (installer) say(buildInstaller());
