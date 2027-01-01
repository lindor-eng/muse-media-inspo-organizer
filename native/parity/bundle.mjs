// `.muse` files: each side exports the same library, and each imports what both made.
//   node parity/bundle.mjs
import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';
import { both, bundle, compare, copy, dump, electron, git, native, old, oldRun, problems, repo, report, run, rustRun, withoutOurs, work } from './common.mjs';
import { picture, serve } from './model.mjs';

/** What's in a `.muse`, with the database as a library's. */
async function contents(file, name) {
  const dir = path.join(work, name, 'library');
  fs.mkdirSync(dir, { recursive: true });
  execFileSync('unzip', ['-q', file, '-d', dir]);
  const manifest = JSON.parse(fs.readFileSync(path.join(dir, 'manifest.json'), 'utf-8'));
  delete manifest.exportedAt; delete manifest.museVersion;
  const listed = execFileSync('unzip', ['-Z1', file], { encoding: 'utf-8' }).trim().split('\n').sort();
  return { manifest, listed, library: withoutOurs(await dump(path.dirname(dir))) };
}

await compare(async () => {
  const at = (name) => path.join(work, 'drop', name);
  const files = await Promise.all(Array.from({ length: 60 }, (_, n) => picture(n, at(`${['Posters', 'Posters/Deep', 'Type'][n % 3]}/p${n}.${['png', 'jpg', 'webp'][n % 4 % 3]}`))));
  await Promise.all([serve('old'), serve('rust')]);
  const film = path.join(repo, 'native/spike/tests/red-then-blue.mp4');
  const [from, into] = [copy(null, 'from'), copy(null, 'into')];
  await Promise.all([
    oldRun(from, [['app:import', [at('Posters'), at('Type'), film], null], ['app:wait'], ['tags:create', 'Größe', '#ff0000'], ['tags:addToImage', '$0.results.0.id', '$2.id'], ['images:trash', '$0.results.1.id'],
      ['images:update', '$0.results.2.id', { title: "It's “quoted” 名前", notes: 'n\nn', source_url: 'https://example.com' }], ['images:delete', '$0.results.3.id']]),
    oldRun(into, [['app:import', files.slice(20, 45), null], ['app:wait'], ['tags:create', 'Größe', null], ['folders:create', 'Mine', null], ['images:update', '$0.results.0.id', { folder_id: '$3.id', title: 'My title' }],
      ['images:trash', '$0.results.1.id'], ['tags:addToImage', '$0.results.2.id', '$2.id']]),
  ]);

  const out = await both('exporting', from, [['bundle:export', '@/out.muse'], ['bundle:export', '@/out.muse']]);
  // 1.6.0 stops dead at this one, so only the Rust side is asked.
  const [nowhere] = await rustRun(copy(from, 'nowhere'), [['bundle:export', '@/no/such/folder.muse']]);
  if (!nowhere.threw) { problems.count++; console.log('✗ exporting to a folder that is not there'); }
  const made = { 'a 1.6.0 bundle': path.join(out.a, 'out.muse'), 'a Rust bundle': path.join(out.b, 'out.muse') };
  const [a, b] = await Promise.all(Object.values(made).map((file, n) => contents(file, `contents-${n}`)));
  report('what the bundles hold', a, b, new Set(), `, ${a.listed.length} files`);
  if (!a.library.rows.images.length || !a.library.rows.image_embeddings.length) throw new Error('nothing was compared');

  const hashes = (await dump(copy(into, 'look'))).rows.images.map((r) => r.hash);
  const damaged = (name, change) => {
    const dir = path.join(work, name);
    fs.mkdirSync(dir);
    execFileSync('unzip', ['-q', made['a 1.6.0 bundle'], '-d', dir]);
    change(dir);
    execFileSync('zip', ['-qr', path.join(work, `${name}.muse`), '.'], { cwd: dir });
    return path.join(work, `${name}.muse`);
  };
  const sql = (file, text) => execFileSync('sqlite3', [file], { input: text });
  const bad = {
    noDatabase: damaged('no-database', (dir) => fs.rmSync(path.join(dir, 'library.db'))),
    noOriginal: damaged('no-original', (dir) => fs.rmSync(path.join(dir, 'originals', fs.readdirSync(path.join(dir, 'originals')).sort()[7]))),
    noThumbnails: damaged('no-thumbnails', (dir) => fs.rmSync(path.join(dir, 'thumbnails'), { recursive: true })),
    notDatabase: damaged('not-database', (dir) => fs.writeFileSync(path.join(dir, 'library.db'), 'nonsense '.repeat(500))),
    notZip: files[0], missing: at('nothing.muse'),
  };
  const checks = Object.entries(made).flatMap(([name, file]) => [
    both(`${name} into a library, replacing some`, into, [['bundle:inspect', file], ['bundle:apply', hashes.filter((_, n) => n % 2)], ['images:query', {}, 0, 0], ['folders:getAll'], ['tags:getAll'], ['bundle:inspect', file], ['bundle:apply', hashes]]),
    both(`${name} into an empty library`, null, [['bundle:inspect', file], ['bundle:cancel'], ['bundle:inspect', file], ['bundle:apply', []], ['images:getCounts']]),
  ]);
  await Promise.all([...checks, both('bundles with something wrong', into, Object.values(bad).flatMap((file) => [['bundle:inspect', file], ['bundle:apply', hashes.slice(0, 5)], ['bundle:cancel']]))]);

  // Better than 1.6.0 on purpose: it can't import a board listed before the one it's on.
  const moved = damaged('moved', (dir) => sql(path.join(dir, 'library.db'), "INSERT INTO folders (id, name) VALUES ('late', 'Made last'); UPDATE folders SET parent_id = 'late' WHERE name = 'Posters';"));
  const [x, y] = [copy(null, 'moved-old'), copy(null, 'moved-rust')];
  const ops = [['bundle:inspect', moved], ['bundle:apply', []], ['folders:getAll'], ['images:getCounts']];
  const [refused, done] = await Promise.all([oldRun(x, ops), rustRun(y, ops)]);
  const fine = done[1].added === a.library.rows.images.length && done[2].some((f) => f.name === 'Posters' && f.parent_id === 'late');
  if (!fine) problems.count++;
  console.log(`${fine ? '✓' : '✗'} a board made before the one it's on: 1.6.0 ${refused[1].threw ? `refuses (${refused[1].threw})` : 'takes it'}, Rust ${fine ? 'imports it' : JSON.stringify(done[1]).slice(0, 200)}`);
});
