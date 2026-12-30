// Does the same things to copies of a library with 1.6.0's own code and with the Rust core, then
// compares every answer and everything left in the database.
//   node parity/library.mjs [<user data folder>]
// It makes its own library; a folder given is tried too, and only ever copied, never opened.
import fs from 'node:fs';
import path from 'node:path';
import { both, bundle, compare, copy, differences, dump, electron, git, old, oldRun, problems, repo, report, run, rustRun, work } from './common.mjs';

const given = process.argv[2] && path.resolve(process.argv[2]);

const everything = [
  ['folders:getAll'], ['tags:getAll'], ['images:getCounts'], ['images:query', {}, 0, 0], ['images:query', {}], ['images:query', {}, 7, 5], ['images:query', {}, -1, 3],
  ['images:query', { is_trashed: true }, 0, 0], ['images:query', { is_trashed: false }, 0, 0], ['images:query', { untagged: true }, 0, 0],
  ['images:query', { folder_id: null }, 0, 0], ['images:query', { file_type: 'png' }, 0, 0], ['images:query', { file_type: 'mp4' }, 0, 0], ['similarity:load'], ['preferences:get'],
];

async function reading(from) {
  const { rows } = await dump(copy(from, 'look'));
  const ops = [...everything];
  for (const f of rows.folders) ops.push(['images:query', { folder_id: f.id }, 0, 0]);
  for (const t of rows.tags.slice(0, 150)) ops.push(['images:query', { tag_ids: [t.id] }, 0, 0]);
  ops.push(['images:query', { tag_ids: rows.tags.slice(0, 5).map((t) => t.id), untagged: false }, 0, 0], ['images:getById', 'nobody'], ['test:withoutPalettes']);
  for (const i of rows.images) ops.push(['images:getById', i.id], ['tags:getForImage', i.id], ['colors:getForImage', i.id]);
  return { ops, rows };
}

function changing(rows) {
  const [i, j, k, l, m] = rows.images.filter((r) => !r.is_trashed).map((r) => r.id);
  const ops = [];
  const add = (...op) => ops.push(op) - 1;
  const board = add('folders:create', 'Örtlich "quoted" ', null);
  const inner = add('folders:create', 'Inside', `$${board}.id`);
  const second = add('folders:create', 'Second inside', `$${board}.id`);
  add('folders:create', 'Lost', 'no-such-board');
  add('folders:update', `$${second}.id`, { name: 'Renamed', color: '#ff8800' });
  add('folders:update', `$${second}.id`, { parent_id: null, sort_order: 0 });
  add('folders:update', `$${second}.id`, { color: null });
  add('folders:update', 'nobody', { name: 'x' });
  add('images:update', i, { folder_id: `$${board}.id`, title: 'Naïve 名前 🎨', notes: "it's", source_url: 'https://example.com/?a=1&b=2' });
  add('images:update', j, { folder_id: `$${inner}.id` });
  add('images:update', j, { alt_text: '' });
  add('images:update', 'nobody', { title: 'x' });
  add('images:update', k, { folder_id: 'no-such-board' });
  add('folders:getAll');
  const tag = add('tags:create', 'zz new tag');
  add('tags:create', 'zz new tag', '#123456');
  const upper = add('tags:create', 'ZZ new tag', '#123456');
  for (const image of [i, j]) add('tags:addToImage', image, `$${tag}.id`);
  add('tags:addToImage', i, `$${tag}.id`);
  add('tags:addToImage', k, `$${upper}.id`);
  add('tags:addToImage', 'nobody', `$${upper}.id`);
  add('tags:getAll');
  add('tags:getForImage', i);
  add('tags:removeFromImage', i, `$${tag}.id`);
  add('tags:removeFromImage', i, `$${tag}.id`);
  add('images:trash', k);
  add('tags:getAll');
  add('tags:removeFromImage', k, `$${upper}.id`);
  add('images:trash', l); add('images:trash', 'nobody');
  add('images:query', { is_trashed: true }, 0, 0);
  add('images:getCounts');
  add('images:restore', l);
  add('images:delete', m); add('images:delete', 'nobody');
  add('folders:delete', `$${board}.id`);
  add('folders:getAll');
  add('images:getById', i); add('images:getById', j);
  add('images:restoreAll');
  add('images:trash', k); add('images:trash', l);
  add('images:emptyTrash');
  add('images:emptyTrash');
  add('test:colors', i, path.join(repo, 'resources/icon.iconset/icon_256x256.png'));
  add('test:markChanged', i); add('test:markChanged', 'nobody');
  const known = rows.tags.find((t) => rows.image_tags.some((l2) => l2.tag_id === t.id && l2.image_id !== m && l2.image_id !== k && l2.image_id !== l));
  if (known) add('tags:delete', known.id);
  add('test:claimDevice', 'machine-1'); add('test:claimDevice', 'machine-1'); add('test:claimDevice', '');
  add('similarity:save', { maxResults: 100 }); add('similarity:save', { similarityFloor: 'strict' }); add('similarity:save', { maxResults: 1 });
  add('similarity:save', { similarityFloor: null, maxResults: 0 }); add('similarity:save', { similarityFloor: 'broad', maxResults: 23 }); add('similarity:load');
  add('preferences:set', { emptyTrashAfterDays: 30 }); add('preferences:set', { emptyTrashAfterDays: 5 });
  add('preferences:set', { captureFolderId: 'abc', acceptCaptures: false, lastUpdateCheck: { at: 1798500000123, upToDate: true, latestVersion: null, error: null } });
  add('preferences:set', { captureFolderId: null, emptyTrashAfterDays: 7 }); add('preferences:get');
  return [...ops, ...everything];
}

/** Saved settings in shapes earlier versions left, or that no version would. */
async function oddSettings() {
  const shapes = [
    '{"minCosineEnabled":false,"minCosine":0.5}', '{"minCosineEnabled":true,"minCosine":0.42,"maxResults":20}', '{"minCosineEnabled":true,"minCosine":0.5}',
    '{"minCosineEnabled":true,"minCosine":0.7}', '{"minCosineEnabled":true}', '{"matchStrength":"low"}', '{"matchStrength":"medium","minCosineEnabled":false}', '{"matchStrength":"high","maxResults":"30"}',
    '{"similarityFloor":"high"}', '{"similarityFloor":"nonsense"}', '{"similarityFloor":null,"matchStrength":"high"}', '{"maxResults":0}', '{"maxResults":-5}', '{"maxResults":7.5}', '{"maxResults":1000}',
    '{"maxResults":null}', '{"maxResults":true}', '{"maxResults":"x"}', '{"maxResults":""}', '{}', 'null', '[]', '7', 'not json', '',
  ];
  const files = [
    '{"checkUpdatesOnLaunch":"no","emptyTrashAfterDays":31,"captureFolderId":5}', '{"emptyTrashAfterDays":90,"describeImports":false,"extra":1}', '{"emptyTrashAfterDays":"30"}',
    '{"lastUpdateCheck":{"at":"x"}}', '{"lastUpdateCheck":{"at":5,"upToDate":false,"latestVersion":"1.7.0","error":null}}', 'null', '[]', '', '{"acceptCaptures":false',
  ];
  const db = (dir, sql) => run('/usr/bin/sqlite3', [path.join(dir, 'library/library.db')], dir, sql);
  const base = copy(null, 'odd-base');
  await oldRun(base, []);
  const cases = [...shapes.map((v) => ['similarity', v]), ...files.map((v) => ['preferences', v])];
  const read = await Promise.all(cases.map(async ([kind, value], n) => {
    const dirs = [copy(base, `odd-${n}-old`), copy(base, `odd-${n}-rust`)];
    for (const dir of dirs) {
      if (kind === 'preferences') fs.writeFileSync(path.join(dir, 'preferences.json'), value);
      else await db(dir, `INSERT INTO settings (key, value) VALUES ('visual_similarity_prefs', '${value}');`);
    }
    const ops = kind === 'preferences' ? [['preferences:get']] : [['similarity:load'], ['similarity:save', { maxResults: 9 }], ['similarity:load']];
    const [a, b] = await Promise.all([oldRun(dirs[0], ops), rustRun(dirs[1], ops)]);
    return [value, differences(a, b)];
  }));
  const wrong = read.filter(([, d]) => d.length);
  if (wrong.length) problems.count++;
  console.log(`${wrong.length ? '✗' : '✓'} ${cases.length} odd saved settings are read the same way`);
  for (const [value, d] of wrong) console.log(`    ${value}${d.join('; ')}`);
}

await compare(async () => {
  const jobs = [both('a new library', null, everything), oddSettings()];
  const past = git('log', '--format=%h', '--', 'src/main/database/schema.ts').trim().split('\n').slice(1);
  for (const commit of past) jobs.push((async () => {
    const source = path.join(work, `schema-${commit}.ts`);
    fs.writeFileSync(source, git('show', `${commit}:src/main/database/schema.ts`));
    await bundle(source, source.replace('.ts', '.cjs'));
    const from = copy(null, `made-${commit}`);
    await run(electron, [old, 'make', source.replace('.ts', '.cjs')], from);
    await both(`a library from ${commit}`, from, everything);
  })());
  await Promise.all(jobs);

  const filled = copy(null, 'filled');
  await run(electron, [old, 'fill'], filled);
  for (const from of [filled, given].filter(Boolean)) {
    const { ops, rows } = await reading(from);
    const [, written] = await Promise.all([both(`reading ${path.basename(from)}`, from, ops), both(`changing ${path.basename(from)}`, from, changing(rows))]);
    // Taking turns: each carries on with what the other left.
    const [x, y] = await Promise.all([rustRun(written.a, everything), oldRun(written.b, everything)]);
    report('  then taking turns on one library', y, x, new Set());
  }
});
