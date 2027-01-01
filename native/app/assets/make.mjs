// Takes the icons and colours from the packages 1.6.0 uses, so both apps draw the same ones.
//   node app/assets/make.mjs
import fs from 'node:fs';
import path from 'node:path';
import { createRequire } from 'node:module';
import { fileURLToPath, pathToFileURL } from 'node:url';

const app = path.dirname(path.dirname(fileURLToPath(import.meta.url)));
const repo = path.join(app, '../..');
const require = createRequire(path.join(repo, 'package.json'));
const { createElement } = require('react');
const { renderToStaticMarkup } = require('react-dom/server');
const lucide = await import(pathToFileURL(path.join(repo, 'node_modules/lucide-react/dist/esm/lucide-react.mjs')));

const used = new Set();
const shades = new Set();
for (const file of fs.readdirSync(path.join(repo, 'src/renderer'), { recursive: true }).filter((f) => f.endsWith('.tsx'))) {
  const text = fs.readFileSync(path.join(repo, 'src/renderer', file), 'utf-8');
  for (const [, names] of text.matchAll(/import \{([^}]*)\} from 'lucide-react'/g)) {
    for (const name of names.split(',')) if (name.trim()) used.add(name.trim().split(' as ')[0]);
  }
  for (const [, shade] of text.matchAll(/\b((?:gray|blue|red|green|yellow|amber|purple)-\d{2,3})\b/g)) shades.add(shade);
}

const snake = (name) => name.replace(/([a-z])([A-Z])/g, '$1_$2').toLowerCase();
const icons = [...used].sort();
for (const name of icons) {
  const svg = renderToStaticMarkup(createElement(lucide[name], { size: 24 })).replace(/ class="[^"]*"| aria-hidden="true"/g, '').replaceAll('currentColor', '#000');
  fs.writeFileSync(path.join(app, 'assets/icons', `${snake(name)}.svg`), `${svg}\n`);
}

// Tailwind writes its colours as OKLCH. Chromium shows them on the display's own terms, wider than
// sRGB where they are, so ours are Display P3 as the window is.
const theme = fs.readFileSync(path.join(repo, 'node_modules/tailwindcss/theme.css'), 'utf-8');
const p3 = ([l, c, h]) => {
  const [a, b] = [c * Math.cos((h * Math.PI) / 180), c * Math.sin((h * Math.PI) / 180)];
  const [L, M, S] = [l + 0.3963377774 * a + 0.2158037573 * b, l - 0.1055613458 * a - 0.0638541728 * b, l - 0.0894841775 * a - 1.291485548 * b].map((v) => v ** 3);
  const srgb = [4.0767416621 * L - 3.3077115913 * M + 0.2309699292 * S, -1.2684380046 * L + 2.6097574011 * M - 0.3413193965 * S, -0.0041960863 * L - 0.7034186147 * M + 1.707614701 * S];
  const wide = [[0.8224621, 0.177538, 0], [0.0331941, 0.9668058, 0], [0.0170827, 0.0723974, 0.9105199]].map((row) => row.reduce((sum, k, i) => sum + k * srgb[i], 0));
  return wide.map((v) => Math.round(255 * Math.min(1, Math.max(0, v <= 0.0031308 ? 12.92 * v : 1.055 * v ** (1 / 2.4) - 0.055))));
};
const colors = [...shades].sort((a, b) => a.localeCompare(b, 'en', { numeric: true })).map((shade) => {
  const [, l, c, h] = new RegExp(`--color-${shade}: oklch\\(([\\d.]+)% ([\\d.]+) ([\\d.]+)\\)`).exec(theme);
  const hex = p3([l / 100, Number(c), Number(h)]).map((v) => v.toString(16).padStart(2, '0')).join('');
  return `pub const ${shade.replace('-', '_').toUpperCase()}: u32 = 0x${hex};`;
});
fs.writeFileSync(path.join(app, 'src/palette.rs'), `//! Tailwind's colours in Display P3. Written by \`assets/make.mjs\`.\n#![allow(dead_code)]\n\n${colors.join('\n')}\n`);
console.log(`${icons.length} icons, ${colors.length} colours`);
