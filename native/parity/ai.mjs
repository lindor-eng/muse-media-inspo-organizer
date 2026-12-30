// Describes, tags, indexes and searches the same library with 1.6.0's own code and with the Rust
// core. A stand-in for Ollama gives both the same replies and keeps what each asked, so the requests
// are compared to the byte as well as the results. It says nothing about how good real replies are.
//   node parity/ai.mjs
import { createHash } from 'node:crypto';
import fs from 'node:fs';
import http from 'node:http';
import path from 'node:path';
import { createRequire } from 'node:module';
import { both, compare, copy, dump, electron, environment, old, problems, repo, run, work } from './common.mjs';

const sharp = createRequire(path.join(repo, 'package.json'))('sharp');
const number = (text) => createHash('sha256').update(text).digest().readUInt32LE(0);
const words = 'poster neon grid serif brutalist forest portrait skyline orange blue pastel minimal chrome texture collage type editorial people cat ocean desert night glass paper ink map toy car flower concrete warm cream'.split(' ');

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
const briefs = {
  'neon night posters': brief(['neon night posters', 'something made up'], ['cats']), 'brutalist concrete and pastel flower': brief(['brutalist concrete', 'pastel flower', 'no such', 'without x']),
  'warm portrait, no people': brief(['warm portrait'], ['People', 'x', 'cat (any)'], [{ name: 'warm', hex: '#e08a3c' }, { name: 'bad', hex: 'red' }]), 'blue ocean': 'not json', 'black and white skyline': brief(['skyline'], [], [], true),
  'orange desert or chrome car': 'fail', 'texture, paper, ink': brief([], null, null), 'glass without 名前': brief(['glass'], ['名前']), 'type + grid': '[]', 'serif editorial': brief(['serif'], [], [{ name: 'cream', hex: 'F0EEE8' }]), 'toy map': brief('toy'),
};
const lists = ['1. A neon poster glowing over a city street at night\n2) Brutalist concrete tower under an orange sky\n- too short\n* A pastel flower laid on cream paper with ink type\n4. One more than was asked for, about a chrome car', 'No list, but a line long enough to be taken for one', ''];

function answer(url, body) {
  if (url === '/api/tags') return { models: [] };
  const ask = JSON.parse(body);
  if (url === '/api/embeddings') return ask.prompt.includes('unembeddable') ? null : { embedding: embed(ask.prompt.replace(/^search_\w+: /, '')) };
  const n = number(body);
  if (ask.format?.properties.score) return { response: ['{"score": 8, "reason": "fits"}', '{"score":2,"reason":"no"}', '{"score": 6, "reason": "cut o', '{"score":3.5,"reason":""}', '{"reason":"none"}', '{"score":44}', 'nonsense', '{"score":4,"reason":"x"}'][n % 8] };
  if (ask.format) { const reply = briefs[/Brief: "(.*)"/.exec(ask.prompt)[1]]; return reply === 'fail' ? null : { response: reply }; }
  if (ask.images) return n % 17 === 0 ? null : { response: replies[n % replies.length] };
  return { response: lists[n % lists.length] };
}

const asked = { old: [], rust: [] };
async function serve(side) {
  const server = http.createServer((req, res) => {
    let body = '';
    req.on('data', (d) => { body += d; });
    req.on('end', () => {
      if (body) asked[side].push(`${req.url} ${body}`);
      const reply = answer(req.url, body);
      res.writeHead(reply ? 200 : 500, { 'content-type': 'application/json' });
      res.end(reply ? JSON.stringify(reply) : 'broken');
    });
  });
  await new Promise((ready) => server.listen(0, '127.0.0.1', ready));
  server.unref();
  environment[side].MUSE_OLLAMA = `http://127.0.0.1:${server.address().port}`;
}

/** The same thing done by both, with every request it took. */
async function together(what, from, ops) {
  asked.old = []; asked.rust = [];
  const dirs = await both(what, from, ops);
  const at = asked.old.findIndex((a, i) => a !== asked.rust[i]);
  const same = at < 0 && asked.old.length === asked.rust.length;
  if (!same) problems.count++;
  console.log(`${same ? '✓' : '✗'} ${what}: ${asked.old.length} requests to the model`);
  if (!same) for (const side of ['old', 'rust']) console.log(`    ${side} ${asked[side].length}: ${asked[side][Math.max(at, 0)]?.slice(0, 280)}`);
  return dirs;
}

await compare(async () => {
  const pictures = await Promise.all(Array.from({ length: 60 }, async (_, n) => {
    const file = path.join(work, `picture-${n}.png`);
    const [w, h] = n % 7 ? [90, 60] : [1300, 700];
    const [a, b] = [number(`a${n}`), number(`b${n}`)];
    const data = Buffer.from(Array.from({ length: w * h * 3 }, (_, i) => (Math.floor(i / 3) % w < w * (0.3 + (n % 5) / 10) ? a : b) >> ((i % 3) * 8) & 255));
    return sharp(data, { raw: { width: w, height: h, channels: 3 } }).png().toFile(file).then(() => file);
  }));
  await Promise.all([serve('old'), serve('rust')]);
  const filled = copy(null, 'filled');
  await run(electron, [old, 'fill'], filled, '', { MUSE_PICTURES: JSON.stringify(pictures) });
  const { rows } = await dump(copy(filled, 'look'));
  const live = rows.images.filter((r) => !r.is_trashed);
  const film = path.join(repo, 'native/spike/tests/red-then-blue.mp4');

  const describe = [['ai:outdated']];
  for (const [n, r] of rows.images.slice(0, 90).entries()) describe.push(['ai:describe', r.id, n % 2 === 0], ['images:getById', r.id], ['tags:getForImage', r.id]);
  describe.push(['ai:describe', 'nobody', false], ['ai:outdated'], ['import', [film], null], ['ai:describe', '$272.results.0.id', false], ['ai:index', '$272.results.0.id', film], ['images:getById', '$272.results.0.id'], ['tags:getAll']);
  const film_at = describe.findIndex(([name]) => name === 'import');
  const describing = JSON.parse(JSON.stringify(describe).replaceAll('$272', `$${film_at}`));

  // Captions with something in common, then vectors made from them.
  const index = [['ai:upgrade'], ['ai:upgrade']];
  for (const r of rows.images) {
    const pick = (k) => words[number(`${r.id}${k}`) % words.length];
    index.push(['images:update', r.id, { alt_text: number(r.id) % 23 ? `A ${pick(1)} ${pick(2)} with ${pick(3)}` : '', notes: `${pick(4)} and ${pick(5)}` }]);
    if (number(r.id) % 9) index.push(['ai:index', r.id, r.thumbnail_path ?? 'missing']);
  }
  const [{ a: indexed }] = await Promise.all([together('indexing', filled, index)]);
  await together('describing', filled, describing);

  await together('searching', indexed, ['neon poster', 'a cat', 'warm orange desert at night', 'nothing like any of it', 'unembeddable', '', '名前'].flatMap((q) => [['ai:search', q, 200, false], ['ai:search', q, 20, true], ['ai:search', q, 3, false], ['ai:search', q, 5000, false]]));
  await together('moodboards', indexed, Object.keys(briefs).flatMap((b) => [['ai:moodboard', b, 24, false], ['ai:moodboard', b, 24, true], ['ai:moodboard', b, 5, true]]));
  const alike = [];
  for (const settings of [{}, { similarityFloor: 'broad' }, { similarityFloor: 'balanced', maxResults: 48 }, { similarityFloor: 'strict', maxResults: 4 }]) {
    alike.push(['similarity:save', settings]);
    for (const r of live.slice(0, 40)) alike.push(['ai:similar', r.id, false], ['ai:similar', r.id, true]);
  }
  await together('similar pictures', indexed, [...alike, ['ai:similar', 'nobody', false]]);
  environment.old.MUSE_OLLAMA = environment.rust.MUSE_OLLAMA = 'http://127.0.0.1:1';
  await together('without Ollama', indexed, [['ai:search', 'neon', 20, false], ['ai:moodboard', 'neon', 24, true], ['ai:similar', live[0].id, false], ['ai:describe', live[0].id, true], ['ai:index', live[0].id, pictures[0]], ['ai:upgrade']]);
});
