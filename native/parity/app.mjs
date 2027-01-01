// The app as a whole, but for its window: imports with the AI following behind, describing again, what
// Muse does by itself, the Trash and dragging out. What the window is told is compared as well.
//   node parity/app.mjs
import fs from 'node:fs';
import path from 'node:path';
import { both, compare, copy, dump, environment, oldRun, problems, repo, rustRun, work } from './common.mjs';
import { picture, serve } from './model.mjs';

const film = path.join(repo, 'native/spike/tests/red-then-blue.mp4');

await compare(async () => {
  const at = (name) => path.join(work, 'drop', name);
  const files = await Promise.all(Array.from({ length: 14 }, (_, n) => picture(n, at(`${n < 6 ? 'loose' : 'Board'}/p${n}.${['png', 'jpg', 'webp'][n % 3]}`))));
  fs.writeFileSync(at('one.muse'), 'x');
  fs.writeFileSync(at('notes.txt'), 'x');
  const data = (file) => fs.readFileSync(file).toString('base64');
  // Slow enough that what's added while it works is added while it works on both sides.
  await Promise.all([serve('old', 80), serve('rust', 80)]);
  const events = ['app:events'], wait = ['app:wait'];

  const importing = both('importing', null, [
    ['folders:create', 'Captures', null],
    ['app:import', files.slice(0, 3), null], wait, events,
    ['app:import', [files[0], at('notes.txt'), at('missing.png')], '$0.id'], wait, events,
    ['app:import', [at('one.muse')], null], events, ['app:import', [at('one.muse'), at('Board')], null], wait, events,
    ['app:import', [], null], wait, events,
    ['app:import', [film], '$0.id'], wait, events,
    ['app:bytes', data(files[3]), 'pasted', '$0.id'], ['app:bytes', data(files[3]), 'again.png', null], wait, events,
    ['app:address', `data:image/png;base64,${data(files[4])}`, null], ['app:address', 'ftp://x', null], wait, events,
    ['app:captured', data(files[5]), 'web.png'], wait, events,
    ['preferences:set', { captureFolderId: '$0.id' }], ['app:captured', data(files[5]), 'web.png'], ['app:captured', data(files[1]), 'web.jpg'],
    ['images:trash', '$1.results.0.id'], ['app:captured', data(files[0]), 'back.png'], ['app:captured', Buffer.from('not a picture').toString('base64'), 'bad.png'], wait, events,
    ['preferences:set', { captureFolderId: 'gone', describeImports: false }], ['images:delete', '$1.results.1.id'], ['app:captured', data(files[1]), 'web.jpg'], wait, events,
    ['app:reanalyze', ['$1.results.0.id', '$1.results.2.id']], wait, events, ['app:reanalyze', []], ['app:reanalyze', ['nobody']], wait, events,
    ['app:reanalyzeAll'], wait, events, ['tags:getAll'],
  ]);

  // Imported by 1.6.0, with what it said about them out of date.
  const started = copy(null, 'started');
  await oldRun(started, [['folders:create', 'B', null], ['app:import', files, '$0.id'], ['app:import', [film], null], ['app:wait'],
    ['test:sql', `UPDATE images SET captions_version = 1 WHERE rowid < 9; DELETE FROM image_colors WHERE image_id IN (SELECT id FROM images WHERE rowid % 3 = 0);
      INSERT INTO sync_received (image_id) SELECT id FROM images WHERE rowid = 2; UPDATE images SET is_trashed = 1, trashed_at = datetime('now', '-' || ((rowid - 9) * 18 + 1) || ' days') WHERE rowid > 9`]]);
  const { rows } = await dump(copy(started, 'look'));
  const ids = rows.images.map((r) => r.id);
  if (!rows.images.some((r) => r.trashed_at)) throw new Error('nothing has a date to be swept by');

  // Asked for while it's at work: the third and fourth move up, and the first is done once more.
  const lanes = both('two lanes', started, [['app:upgradeCaptions'], ['test:pause', 40], ['app:reanalyze', [ids[2], ids[3], ids[0]]], events, ['app:upgradeCaptions'], wait, events, ['app:upgradeCaptions'], events, ['app:reanalyzeAll'], wait, events]);
  const alone = both('by itself', started, [['test:withoutPalettes'], ['app:palettes'], ['test:withoutPalettes'], ['app:sweep'], events,
    ...[90, 30, 7, 7, 0].flatMap((days) => [['preferences:set', { emptyTrashAfterDays: days }], ['test:pause', 150], ['app:sweep'], events, ['images:getCounts']])]);

  const names = ['photo.jpg', 'PHOTO.JPG', 'photo.avif', 'photo', 'a/b:c.png', '..hidden.png', '.png', '', '/', 'tar.gz.zip', 'x.toolong', 'é名前🎨.webp', 'n'.repeat(260), ' space .png ', 'back\\slash::\tq.png', 'dot.', 'photo 2.jpg', 'a_:_b.jpg', '...', 'a:b/'];
  const quote = (s) => `'${s.replaceAll("'", "''")}'`;
  const named = names.flatMap((name, n) => [`UPDATE images SET filename = ${quote(name)}, is_trashed = 0 WHERE id = ${quote(ids[n % ids.length])}`]);
  const batch = (from) => [['test:sql', named.slice(from, from + ids.length).join(';')], ['drag', ids]];
  const dates = ['2020-02-29T12:34:56.789Z', '1969-07-20T20:17:40.001Z', 'not a date'];
  const dragging = both('dragging out', started, [
    ['test:sql', ids.map((id, n) => `UPDATE images SET file_modified_at = ${quote(dates[n % 3])} WHERE id = ${quote(id)} AND ${n} < 6`).join(';')],
    ...batch(0), ...batch(ids.length), ['drag', [film, 'nobody', ids[0], ids[0]]], ['drag', []], ['drag', ['nobody']],
    ['test:sql', `UPDATE images SET thumbnail_path = NULL WHERE id IN (${quote(ids[0])}, ${quote(ids[14])}); UPDATE images SET thumbnail_path = '/gone.webp' WHERE id = ${quote(ids[1])}`],
    ...[0, 1, 14].map((n) => ['drag', [ids[n]]]),
    ['drag:holds', '$2.files.0'], ['drag:holds', files[0]], ['drag:holds', '@/tmp/Muse Drag'], ['drag:holds', '@/tmp/Muse Drag/../x'], ['drag:holds', '@/tmp/Muse Drag 2/x'],
    ['app:import', '$2.files', null], events, ['app:import', ['$2.files.0', files[0]], null], events, ['drag:clear'], ['app:import', '$2.files', null], events,
  ]);
  // 1.6.0 does these from the file that opens its window, which can't run here, so what's expected is
  // written out. The first is on the real timers.
  const check = (what, fine, seen) => {
    if (!fine) problems.count++;
    console.log(`${fine ? '✓' : '✗'} ${what}${fine ? '' : `: ${JSON.stringify(seen).slice(0, 400)}`}`);
  };
  const launched = copy(started, 'launch');
  fs.writeFileSync(path.join(launched, 'preferences.json'), '{"emptyTrashAfterDays":30}');
  const launch = rustRun(launched, [['test:sql', "DELETE FROM settings WHERE key = 'embedding_index_version'"], ['preferences:get'], ['images:getCounts'], ['app:start'],
    ['test:pause', 16500], ['app:wait'], ['test:withoutPalettes'], ['images:getCounts'], ['ai:outdated'], events, ['app:upgradeIndex'], events]).then((said) => {
    const heard = said[9], n = heard.filter(([kind, , , status]) => kind === 'indexing' && /search index/i.test(status));
    check('at launch, palettes are filled in', said[6].length === 0, said[6]);
    check('at launch, the search index is upgraded', n.length > 1 && n[0][3] === `Upgrading search index 1 of ${n.length}...` && n.at(-1)[1] === n.length && n.at(-1)[3] === 'Search index upgraded', n);
    check('and only once', said[11].length === 0, said[11]);
    check('at launch, old captions are redone', heard.some(([, , , status]) => /^Upgrading captions 1 of/.test(status)) && said[8].length === 0, [said[8], heard]);
    check('at launch, the Trash is swept', said[7].trashed < said[2].trashed && said[7].total === said[2].total && heard.some(([kind]) => kind === 'changed'), [said[2], said[7]]);
  });
  await Promise.all([importing, lanes, alone, dragging, launch]);

  environment.old.MUSE_OLLAMA = environment.rust.MUSE_OLLAMA = 'http://127.0.0.1:1';
  await both('without Ollama', started, [['app:import', [at('Board')], null], ['app:reanalyze', [ids[0]]], wait, events, ['app:upgradeCaptions'], wait, events]);
});
