// Describes, tags, indexes and searches the same library with 1.6.0's own code and with the Rust
// core. A stand-in for Ollama gives both the same replies and keeps what each asked, so the requests
// are compared to the byte as well as the results. It says nothing about how good real replies are.
//   node parity/ai.mjs
import path from 'node:path';
import { asked, briefs, number, picture, serve, words } from './model.mjs';
import { both, compare, copy, dump, electron, environment, old, problems, repo, run, work } from './common.mjs';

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
  const pictures = await Promise.all(Array.from({ length: 60 }, (_, n) => picture(n, path.join(work, `picture-${n}.png`))));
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
