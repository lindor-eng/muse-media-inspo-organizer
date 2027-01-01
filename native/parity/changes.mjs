// What one library tells another, and what becomes of it there.
//   node parity/changes.mjs
import { createHash } from 'node:crypto';
import { both, compare, copy, oldRun, run, electron, old, rustRun, differences, problems } from './common.mjs';

const sha = (text) => createHash('sha256').update(text).digest('hex');
const check = (what, found) => { if (found.length) problems.count++; console.log(`${found.length ? '✗' : '✓'} ${what}`); for (const f of found) console.log(`    ${f}`); };

await compare(async () => {
  const from = copy(null, 'from');
  await run(electron, [old, 'fill'], from);
  // Files named as an import names them.
  const named = ['test:sql', `UPDATE images SET original_path = '/x/originals/' || substr(hash || '${'f'.repeat(64)}', 5, 64) || '.' || file_type,
    thumbnail_path = '/x/thumbnails/' || substr(hash || '${'f'.repeat(64)}', 5, 64) || '.webp' WHERE thumbnail_path IS NOT NULL; UPDATE images SET original_path = '/x/originals/' || substr(hash || '${'f'.repeat(64)}', 5, 64) || '.' || file_type`];
  await oldRun(from, [named]);
  const read = [['sync:read', 0, 50], ['sync:read', 50, 500], ['sync:read', 1000, 500], ['sync:read', 1e9, 10], ['sync:pending', 0], ['sync:pending', 900],
    ['sync:rows', [{ tbl: 'images', key: 'p1' }, { tbl: 'folders', key: 'b5' }, { tbl: 'folders', key: 'nobody' }, { tbl: 'image_tags', key: 'p1|poster' }]],
    ['folders:delete', 'b0'], ['images:delete', 'p2'], ['images:update', 'p3', { title: "It's “new”", rating: 5, notes: '東京' }], ['tags:delete', 't0'], ['sync:read', 0, 5000]];
  await both('reading changes', from, read);

  // The whole of one library into an empty one, by each app from each app.
  const [all] = await oldRun(copy(from, 'all'), [['sync:read', 0, 5000]]);
  const [same] = await rustRun(copy(from, 'all-rust'), [['sync:read', 0, 5000]]);
  check('both write the same bytes', JSON.stringify(all) === JSON.stringify(same) ? [] : ['the order of keys, or a number, differs', ...differences(all, same)]);
  await both('a whole library', null, [['sync:missing', all.rows], ['sync:apply', all.rows], ['sync:apply', all.rows], ['sync:missing', all.rows], ['images:getCounts'], ['tags:getAll'], ['folders:getAll'], ['sync:read', 0, 5000]]);

  // One change at a time, into a library with some of it.
  const picture = all.rows.find((r) => r.tbl === 'images' && !r.data.is_trashed && r.data.folder_id && r.data.embedding);
  const tagging = all.rows.find((r) => r.tbl === 'image_tags');
  const board = all.rows.find((r) => r.tbl === 'folders' && r.key === 'b5');
  const later = (row, data, more = {}) => ({ ...row, version: row.version + 1000 + (n += 1), origin: 'f'.repeat(32), ...more, data: { ...row.data, ...data } });
  let n = 0;
  const gone = (row) => { const r = later(row, {}); delete r.data; return { ...r, deleted: true }; };
  const tied = (origin) => ({ ...picture, origin, data: { ...picture.data, title: `from ${origin[0]}` } });
  const made = (id, hash, more = {}) => later(picture, { id, hash, original: `${sha(hash)}.png`, title: id, ...more }, { key: id });
  const link = (image, tag, is_auto = 0) => later(tagging, { image_id: image, tag, tag_color: null, is_auto, confidence: null }, { key: `${image}|${tag}` });
  const folder = (id, parent_id) => later(board, { id, name: id, parent_id }, { key: id });
  const steps = [
    [later(picture, { title: 'Edited' })], [later(picture, { title: 'Edited', notes: 'By the AI', captions_version: 9 })], [later(picture, { title: 'Edited', notes: 'By hand', captions_version: 9 })],
    [later(picture, { title: 'Edited', notes: 'By hand', captions_version: 9, colors: [{ hex_color: '#123456', percentage: 1, sort_order: 0 }], embedding: null, phash: null })],
    [later(picture, { is_trashed: 1, trashed_at: '2026-01-01 00:00:00' })], [later(picture, { is_trashed: 0, trashed_at: null, folder_id: 'nobody', rating: null })], [tied('0'.repeat(32))], [tied('z'.repeat(32))], [picture],
    [gone(picture)], [later(picture, { title: 'Back' })],
    // The same file under two ids: the smaller stays, whichever is here first.
    [made('m5', 'twins'), link('m5', 'kept'), link('m5', 'poster', 1)], [made('m9', 'twins'), link('m9', 'lost')], [made('m1', 'twins', { folder_id: null }), link('m1', 'first')],
    [link(picture.key, 'by hand')], [link(picture.key, 'by the AI', 1)], [gone(link(picture.key, 'by hand'))], [gone(link(picture.key, 'never had'))], [link('nobody', 'x')], [link(picture.key, "a|b 'c' 名前")],
    // Boards out of order, inside each other, and gone.
    [folder('n3', 'n2'), folder('n2', 'n1'), folder('n1', null)], [folder('n1', 'n3')], [folder('c1', 'c2'), folder('c2', 'c1')], [folder('n2', 'nobody')], [gone(folder('n1', null)), later(picture, { folder_id: 'n3' })], [],
  ];
  const into = copy(from, 'into');
  await both('one change at a time', into, steps.flatMap((rows) => [['sync:missing', rows], ['sync:apply', rows], ['images:getCounts']]));
});
