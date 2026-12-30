// Does the same things to 1.6.0's window and the Rust one, both hidden, and puts their pictures side
// by side. Usage: node parity/window.mjs <folder of pictures> <folder for results> [scene]...
// Each result is 1.6.0, then Rust, then where they differ.
import { spawn, execFileSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import readline from 'node:readline';
import { createRequire } from 'node:module';
import { pathToFileURL } from 'node:url';
import { copy, native, repo, rust, rustRun, work, electron } from './common.mjs';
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
      ? code.replace('CAPTURE_PORT = 47821', 'CAPTURE_PORT = 1').replace('OLLAMA_PORT = 11434', 'OLLAMA_PORT = 1')
        .replace("titleBarStyle: 'default',", "titleBarStyle: 'default', show: false, paintWhenInitiallyHidden: true,")
        .replace('contextIsolation: true,', 'contextIsolation: true, backgroundThrottling: false,')
      : null),
  };
  const external = ['electron', 'better-sqlite3', 'sqlite-vec', 'sharp', /^node-vibrant/, 'bonjour-service', 'archiver', 'extract-zip', 'chokidar', 'electron-squirrel-startup'];
  const define = { MAIN_WINDOW_VITE_DEV_SERVER_URL: 'undefined', MAIN_WINDOW_VITE_NAME: '"main_window"' };
  const main = (input, file) => build({ input: path.join(repo, input), platform: 'node', logLevel: 'warn', external, plugins: [hidden], transform: { define }, output: { file: path.join(app, 'build', file), format: 'cjs' } });
  const vite = await import(pathToFileURL(path.join(repo, 'node_modules/vite/dist/node/index.js')));
  await Promise.all([
    main('src/main/index.ts', 'main.cjs'),
    main('src/preload/preload.ts', 'preload.js'),
    vite.build({ root: repo, configFile: path.join(repo, 'vite.renderer.config.ts'), base: './', logLevel: 'warn', build: { outDir: path.join(app, 'renderer/main_window'), emptyOutDir: true } }),
  ]);
  fs.copyFileSync(path.join(native, 'parity/old/window.cjs'), path.join(app, 'build/window.cjs'));
  fs.writeFileSync(path.join(app, 'package.json'), JSON.stringify({ name: 'Muse', productName: 'Muse', version: '1.6.0', main: 'build/window.cjs' }));
  fs.symlinkSync(path.join(repo, 'node_modules'), path.join(app, 'node_modules'));
}

// MARK: - A library with a little of everything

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
    ...boards.map((b) => ['folders:create', b]),
    ...tags.map(([name, color]) => (color ? ['tags:create', name, color] : ['tags:create', name])),
    ['images:query', {}, 0],
  ], { TZ: 'UTC' });
  const failed = made.find((m) => m?.error);
  if (failed) throw new Error(JSON.stringify(failed));
  const values = made.map((m) => m.ok ?? m.value ?? m);
  const images = values.at(-1).images;
  const board = (n) => values[2 + n];
  const tag = (n) => values[2 + boards.length + n];
  await rustRun(dir, [
    ['folders:create', 'Inside', board(0).id],
    ...images.slice(3, 17).map((i) => ['images:update', i.id, { folder_id: board(0).id }]),
    ...images.slice(20, 25).map((i) => ['images:update', i.id, { folder_id: board(1).id }]),
    ...images.slice(0, 9).map((i) => ['tags:addToImage', i.id, tag(0).id]),
    ...images.slice(5, 12).map((i) => ['tags:addToImage', i.id, tag(1).id]),
    ...images.slice(30, 33).map((i) => ['images:trash', i.id]),
    ['preferences:set', { acceptCaptures: false, checkUpdatesOnLaunch: false, describeImports: false }],
  ]);
  return { dir, images: images.length };
}

// MARK: - Both windows

function open(command, args, env) {
  const child = spawn(command, args, { env: { ...process.env, ...env }, stdio: ['pipe', 'pipe', 'pipe'] });
  const lines = readline.createInterface({ input: child.stdout })[Symbol.asyncIterator]();
  let errors = '';
  child.stderr.on('data', (d) => { errors += d; });
  const hear = async () => {
    for (;;) {
      const { value, done } = await lines.next();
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

const openOld = (dir) => open(electron, [app], { MUSE_USER_DATA_DIR: dir, ELECTRON_RUN_AS_NODE: undefined });
const openNew = (dir) => open(path.join(native, 'target/release/muse'), [], { MUSE_USER_DATA_DIR: dir, MUSE_DRIVE: '1', MUSE_OLLAMA: 'http://127.0.0.1:1', MUSE_RESOURCES: '/nowhere', MUSE_CAPTURE_PORT: '0' });

/** Side by side, with how much of the picture differs by enough to see. */
async function compare(name, a, b) {
  const { width, height } = await sharp(a).metadata();
  const raw = async (file) => sharp(file).resize(width, height, { fit: 'fill' }).removeAlpha().raw().toBuffer();
  const [x, y] = await Promise.all([raw(a), raw(b)]);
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

async function play(scene, library) {
  const [dirA, dirB] = ['old', 'new'].map((side) => copy(library.dir, `${scene.name}-${side}`));
  const sides = [openOld(dirA), openNew(dirB)];
  try {
    const [a, b] = await Promise.all(sides.map((s) => s.ready));
    if (JSON.stringify(a.ready) !== JSON.stringify(b.ready)) said(`  the windows are ${a.ready} and ${b.ready}`);
    for (const step of scene.steps) {
      if (step.shot) {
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
}

try {
  if (!fs.existsSync(rust)) throw new Error('first: cargo build --release --example library');
  const [, library] = await Promise.all([buildOld(), makeLibrary()]);
  said(`ready, with ${library.images} items`);
  const wanted = scenes.filter((s) => !only.length || only.includes(s.name));
  // Two at a time, so neither side drops frames for want of the processor.
  const next = async () => { for (let s; (s = wanted.shift());) await play(s, library).catch((e) => { said(`${s.name} failed: ${e.message}`); process.exitCode = 1; }); };
  await Promise.all([next(), next()]);
} finally {
  fs.rmSync(work, { recursive: true, force: true });
}
