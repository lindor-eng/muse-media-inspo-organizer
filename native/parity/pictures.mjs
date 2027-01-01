// Runs 1.6.0's own picture code and the Rust port on the same files and lists every difference in
// thumbnails (byte for byte), sizes, hashes, palettes and colour indexes.
//   node parity/pictures.mjs <folder of pictures>...
// Awkward files (CMYK, 16-bit, transparent, rotated, tiny, broken...) are made and added.
import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { createRequire } from 'node:module';
import { fileURLToPath, pathToFileURL } from 'node:url';

const native = path.dirname(path.dirname(fileURLToPath(import.meta.url)));
const repo = path.dirname(native);
const require = createRequire(path.join(repo, 'package.json'));
const sharp = require('sharp');
const work = fs.mkdtempSync(path.join(os.tmpdir(), 'muse-parity-'));
const bundle = path.join(repo, 'node_modules', `.muse-parity-${process.pid}.mjs`);

const stripes = (width, height, channels, at) => {
  const data = Buffer.alloc(width * height * channels);
  for (let i = 0; i < width * height; i++) at(i % width, Math.floor(i / width)).slice(0, channels).forEach((v, c) => { data[i * channels + c] = v; });
  return sharp(data, { raw: { width, height, channels } });
};
const photo = (w, h, ch = 3) => stripes(w, h, ch, (x, y) => [(x * 7 + y) & 255, (y * 3) & 255, ((x ^ y) * 5) & 255, (x + y) & 255]);

async function awkward() {
  const dir = path.join(work, 'awkward');
  fs.mkdirSync(dir);
  const to = (name) => path.join(dir, name);
  await photo(1601, 1203).jpeg().toFile(to('exact-half.jpg'));
  await photo(3300, 2100).jpeg({ quality: 60 }).toFile(to('large.jpg'));
  await photo(900, 700).jpeg().withMetadata({ orientation: 6 }).toFile(to('rotated.jpg'));
  await photo(900, 700).withIccProfile('p3').jpeg().toFile(to('p3.jpg'));
  await photo(900, 700).toColourspace('cmyk').jpeg().toFile(to('cmyk.jpg'));
  await photo(900, 700).toColourspace('rgb16').png().toFile(to('16-bit.png'));
  await photo(900, 700).greyscale().toColourspace('b-w').png().toFile(to('grey.png'));
  await photo(900, 700, 4).png().toFile(to('transparent.png'));
  await photo(1000, 640, 4).webp().toFile(to('transparent.webp'));
  await photo(1000, 640).webp().toFile(to('plain.webp'));
  await photo(1000, 640).tiff().toFile(to('plain.tiff'));
  await photo(640, 480).gif().toFile(to('plain.gif'));
  await photo(3, 2).png().toFile(to('tiny.png'));
  await photo(1, 1).png().toFile(to('one-pixel.png'));
  await photo(4000, 7).png().toFile(to('sliver.png'));
  for (const [name, c] of [['white', 255], ['black', 0], ['mid-grey', 128]]) await stripes(300, 200, 3, () => [c, c, c]).png().toFile(to(`${name}.png`));
  await stripes(300, 200, 3, () => [20, 60, 200]).png().toFile(to('one-colour.png'));
  await stripes(300, 200, 3, (x) => (x < 150 ? [240, 130, 40] : [20, 60, 200])).png().toFile(to('two-tone.png'));
  for (const [name, w, h] of [['small', 120, 80], ['big', 1200, 900]]) fs.writeFileSync(to(`${name}.svg`), `<svg xmlns="http://www.w3.org/2000/svg" width="${w}" height="${h}"><rect width="100%" height="100%" fill="#e63"/><circle cx="50%" cy="50%" r="30%" fill="#24c"/></svg>`);
  const cut = fs.readFileSync(to('large.jpg'));
  fs.writeFileSync(to('cut-short.jpg'), cut.subarray(0, cut.length / 2));
  fs.writeFileSync(to('not-a-picture.jpg'), 'hello');
  return dir;
}

const near = (a, b) => a === b || (typeof a === 'number' && typeof b === 'number' && Math.abs(a - b) < 1e-9);

try {
  const entry = path.join(work, 'entry.ts');
  fs.writeFileSync(entry, ['color-extractor', 'ai/phash'].map((f) => `export * from ${JSON.stringify(path.join(repo, 'src/main', f))};`).join('\n'));
  const { build } = await import(pathToFileURL(require.resolve('vite')));
  await build({
    root: repo, configFile: false, logLevel: 'error',
    build: {
      ssr: entry, outDir: path.dirname(bundle), emptyOutDir: false, minify: false,
      rollupOptions: { external: (id) => !id.startsWith('.') && !path.isAbsolute(id), output: { format: 'es', entryFileNames: path.basename(bundle) } },
    },
  });
  const old = await import(pathToFileURL(bundle));
  const files = [await awkward(), ...process.argv.slice(2)].flatMap((dir) => fs.readdirSync(dir).filter((f) => !f.startsWith('.')).sort().map((f) => path.join(dir, f)));

  execFileSync('cargo', ['build', '--release', '-q', '-p', 'muse-core', '--example', 'describe'], { cwd: native, stdio: 'inherit' });
  const lines = execFileSync(path.join(native, 'target/release/examples/describe'), [work, ...files], { encoding: 'utf-8', maxBuffer: 1 << 28 });
  const rust = lines.trim().split('\n').map((l) => JSON.parse(l));

  let different = 0;
  for (const [i, file] of files.entries()) {
    const thumb = path.join(work, `${i}-old.webp`);
    const made = await sharp(file).resize(400, 400, { fit: 'inside', withoutEnlargement: true }).webp({ quality: 80 }).toFile(thumb).then(() => true, () => false);
    const size = await sharp(file).metadata().then((m) => [m.width, m.height], () => null);
    const hash = await old.computePHash(file);
    const ix = await old.computeThumbColorIndex(file);
    const was = {
      size, thumbnail: made, phash: hash === null ? null : hash.toString(16).padStart(16, '0'),
      palette: (await old.extractColors(file)).map((c) => [c.hex_color, c.percentage]),
      index: ix && [ix.chromatic, ix.hueBucket, ix.hueStrength, ix.hueDegrees, ix.hueBucketSecondary, ix.hueStrengthSecondary],
    };
    const wrong = Object.keys(was).filter((k) => {
      const [a, b] = [was[k], rust[i][k]].map((v) => (Array.isArray(v) ? v.flat() : [v]));
      return a.length !== b.length || a.some((v, n) => !near(v, b[n]));
    });
    if (made && rust[i].thumbnail && !fs.readFileSync(thumb).equals(fs.readFileSync(path.join(work, `${i}.webp`)))) wrong.push('thumbnail bytes');
    if (wrong.length) {
      different++;
      console.log(`✗ ${path.basename(file)}: ${wrong.join(', ')}`);
      if (different <= 6) for (const k of wrong) if (k in was) console.log(`    1.6.0 ${JSON.stringify(was[k])}\n    Rust  ${JSON.stringify(rust[i][k])}`);
    }
  }
  console.log(`${files.length - different} of ${files.length} pictures match`);
  process.exitCode = different ? 1 : 0;
} finally {
  fs.rmSync(bundle, { force: true });
  fs.rmSync(work, { recursive: true, force: true });
}
