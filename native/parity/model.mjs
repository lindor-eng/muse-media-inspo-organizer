// A stand-in for Ollama, one for each side, giving both the same replies and keeping what each asked.
import { createHash } from 'node:crypto';
import fs from 'node:fs';
import http from 'node:http';
import { createRequire } from 'node:module';
import path from 'node:path';
import { environment, repo } from './common.mjs';

export const number = (text) => createHash('sha256').update(text).digest().readUInt32LE(0);
export const words = 'poster neon grid serif brutalist forest portrait skyline orange blue pastel minimal chrome texture collage type editorial people cat ocean desert night glass paper ink map toy car flower concrete warm cream'.split(' ');

/** Close when they share words, and never far apart, like the real model's. */
function embed(text) {
  const vector = new Float64Array(768).fill(0);
  const add = (seed, by) => { let s = number(seed); for (let i = 0; i < 768; i++) { s = (s * 1103515245 + 12345) % 2147483648; vector[i] += (s / 2147483648 - 0.5) * by; } };
  add('everything', 2.2);
  for (const word of text.toLowerCase().match(/[a-z]+/g) ?? []) add(word, 1);
  return Array.from(vector, (v) => v * 13.7);
}

const replies = [
  'Alt: A red poster on a wall.\nDescription: Bold serif type. It fills the page.\nTags: poster, Red, #bold, serif;type, x, a tag much too long to be any use at all',
  '**Alt:** "A cat asleep on a map"\n**Description:** [Photo of a cat.]\n**Tags:** cat, map, photo',
  'Alt text: Neon sign at night\n\nDescription: A sign glows. Tags: neon, night, glow', 'alt-text:   \nA line below\ndescription:\nAlso below\ntags:\none, two',
  'Just prose about concrete.   It goes on!\nAnd on.\nTags: concrete, prose', 'No structure whatsoever', '', '   ', 'Description: Only this, with no full stop anywhere in it at all and then some more',
  'Alt: 名前 poster 🎨 with “quotes”\nDescription: Text reading "Café". Second? Third.\nTags: Ünï, 東京, café, - dash, * star', `Description: ${'long words go on '.repeat(30)}\nTags: ${Array.from({ length: 20 }, (_, i) => `tag ${i}`).join(', ')}`,
  '\r\nAlt: Windows lines\r\nDescription: First line.\r\nSecond line.\r\nTags: a1, b2\r\n', '- Alt: listed\n- Tags: listed one', 'ALT : SPACED\nTAG: single', "Alt: '[nested]'\nDescription: **bold** end**\nTags: [x1, y1]", 'Tags: only, tags',
];
const brief = (themes, exclusions = [], colors = [], monochrome = false) => JSON.stringify({ facets: themes, exclusions, colors, monochrome });
export const briefs = {
  'neon night posters': brief(['neon night posters', 'something made up'], ['cats']), 'brutalist concrete and pastel flower': brief(['brutalist concrete', 'pastel flower', 'no such', 'without x']),
  'warm portrait, no people': brief(['warm portrait'], ['People', 'x', 'cat (any)'], [{ name: 'warm', hex: '#e08a3c' }, { name: 'bad', hex: 'red' }]), 'blue ocean': 'not json', 'black and white skyline': brief(['skyline'], [], [], true),
  'orange desert or chrome car': 'fail', 'texture, paper, ink': brief([], null, null), 'glass without 名前': brief(['glass'], ['名前']), 'type + grid': '[]', 'serif editorial': brief(['serif'], [], [{ name: 'cream', hex: 'F0EEE8' }]), 'toy map': brief('toy'),
};
const lists = ['1. A neon poster glowing over a city street at night\n2) Brutalist concrete tower under an orange sky\n- too short\n* A pastel flower laid on cream paper with ink type\n4. One more than was asked for, about a chrome car', 'No list, but a line long enough to be taken for one', ''];

/** What a scene can change as it goes: how long the AI is `thinking`, what `models` there are, how a `pull` ends, and what the site has. */
export const world = { models: [], package: 2 };
let changed = [];
export function change(what) {
  Object.assign(world, what);
  for (const go of changed.splice(0)) go();
}
export async function until(key) {
  while (world[key] == null) await new Promise((go) => changed.push(go));
  return world[key];
}

/** Two gigabytes of six, then nothing more until the scene says how it ends. */
async function pull(model, res) {
  if (world.pull === 'refused') { res.writeHead(500).end('the disk is full'); return; }
  const say = (what) => res.write(`${JSON.stringify(what)}\n`);
  res.writeHead(200, { 'content-type': 'application/x-ndjson' });
  say({ status: 'pulling manifest' });
  say({ status: `pulling ${model.length}f3c`, total: 6_100_000_000, completed: 2_400_000_000 });
  await until('pull');
  say({ status: 'success' });
  res.end();
}

function answer(url, body) {
  if (url === '/api/tags') return { models: world.models.map((name) => ({ name })) };
  const ask = JSON.parse(body);
  if (url === '/api/embeddings') return ask.prompt.includes('unembeddable') ? null : { embedding: embed(ask.prompt.replace(/^search_\w+: /, '')) };
  const n = number(body);
  if (ask.format?.properties.score) return { response: ['{"score": 8, "reason": "fits"}', '{"score":2,"reason":"no"}', '{"score": 6, "reason": "cut o', '{"score":3.5,"reason":""}', '{"reason":"none"}', '{"score":44}', 'nonsense', '{"score":4,"reason":"x"}'][n % 8] };
  if (ask.format) { const reply = briefs[/Brief: "(.*)"/.exec(ask.prompt)[1]]; return reply === 'fail' ? null : { response: reply }; }
  if (ask.images) return n % 17 === 0 ? null : { response: replies[n % replies.length] };
  return { response: lists[n % lists.length] };
}

export const asked = { old: [], rust: [] };
export async function serve(side, thinking = 0) {
  const server = http.createServer((req, res) => {
    let body = '';
    req.on('data', (d) => { body += d; });
    req.on('end', () => {
      if (body) asked[side].push(`${req.url} ${body}`);
      if (req.url === '/api/pull') { pull(JSON.parse(body).name ?? JSON.parse(body).model, res); return; }
      const reply = answer(req.url, body);
      setTimeout(() => {
        res.writeHead(reply ? 200 : 500, { 'content-type': 'application/json' });
        res.end(reply ? JSON.stringify(reply) : 'broken');
      }, req.url === '/api/generate' ? world.thinking ?? thinking : 0);
    });
  });
  await new Promise((ready) => server.listen(0, '127.0.0.1', ready));
  server.unref();
  environment[side].MUSE_OLLAMA = `http://127.0.0.1:${server.address().port}`;
}

const sharp = createRequire(path.join(repo, 'package.json'))('sharp');
/** Two-coloured pictures, a different one for each `n`. */
export async function picture(n, file) {
  const [w, h] = n % 7 ? [90, 60] : [1300, 700];
  const [a, b] = [number(`a${n}`), number(`b${n}`)];
  const data = Buffer.from(Array.from({ length: w * h * 3 }, (_, i) => (Math.floor(i / 3) % w < w * (0.3 + (n % 5) / 10) ? a : b) >> ((i % 3) * 8) & 255));
  fs.mkdirSync(path.dirname(file), { recursive: true });
  await sharp(data, { raw: { width: w, height: h, channels: 3 } }).toFile(file);
  return file;
}
