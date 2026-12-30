// Imports the same things with 1.6.0's own code and with the Rust core, then compares the results,
// what was shown, the database, and every file stored, byte for byte.
//   node parity/import.mjs [<folder of pictures and videos>]
import fs from 'node:fs';
import http from 'node:http';
import path from 'node:path';
import { gzipSync } from 'node:zlib';
import { both, compare, copy, problems, repo, rustRun, work } from './common.mjs';
import { drop, make, picture } from './files.mjs';

const given = process.argv[2] && path.resolve(process.argv[2]);
function serve(pictures) {
  const [a, b, c, d, e, f, g, h] = pictures;
  const pages = {
    '/a.png': [200, { 'content-type': 'image/jpeg' }, a], '/photo': [200, { 'content-type': 'image/png; charset=binary' }, b], '/pic.avif': [200, { 'content-type': 'image/avif' }, c],
    '/gone.png': [404, {}, 'no'], '/my%20pic%2Fname.php': [200, { 'content-type': 'image/webp' }, d], '/': [200, { 'content-type': 'image/png' }, e], '/nothing': [200, {}, f],
    '/moved': [302, { location: '/here/final.png?x=1' }, ''], '/here/final.png': [200, {}, f], '/packed.png': [200, { 'content-encoding': 'gzip' }, gzipSync(g)],
    '/bad%zz.png': [200, {}, h], '/round': [302, { location: '/round' }, ''], '/UPPER.PNG': [200, {}, h], '/page.html': [200, { 'content-type': 'text/html' }, '<p>'], '/trail/': [200, { 'content-type': 'IMAGE/GIF' }, h],
  };
  const server = http.createServer((req, res) => { const [status, headers, body] = pages[req.url.split('?')[0]] ?? [500, {}, '']; res.writeHead(status, headers); res.end(body); });
  return new Promise((ready) => server.listen(0, '127.0.0.1', () => { server.unref(); ready(server); }));
}

await compare(async () => {
  const names = await make();
  const at = (...p) => path.join(drop, ...p);
  const loose = fs.readdirSync(at('loose')).map((n) => at('loose', n));
  const films = fs.readdirSync(at('films')).map((n) => at('films', n));

  const web = await Promise.all(Array.from({ length: 8 }, (_, i) => picture(path.join(work, 'web', `${i}.png`))));
  const server = await serve(web.map((f) => fs.readFileSync(f)));
  const site = `http://127.0.0.1:${server.address().port}`;
  const b64 = async (n) => fs.readFileSync(await picture(path.join(work, 'web', `d${n}.png`))).toString('base64');
  const [d1, d2, d3, d4, d5, d6] = await Promise.all([1, 2, 3, 4, 5, 6].map(b64));

  // What's dropped alone, all at once, twice, and on a board with matching boards in it already.
  const drops = [['folders:create', 'refs', null], ['folders:create', 'DEEP', '$0.id'], ['folders:create', 'Inbox', null]];
  drops.push(['import', names.map((n) => at(n)), null], ['import', names.map((n) => at(n)), '$2.id'], ['import', [at('Refs'), at('missing'), at('loose/words.txt')], '$2.id'], ['import', [], null], ['import', [at('Export.muse')], null], ['folders:getAll']);
  const each = [...names, 'missing'].flatMap((n) => [['import', [at(n)], null]]);
  const back = [
    ['folders:create', 'Board', null], ['import', [at('loose/SHOUT.PNG')], null], ['images:trash', '$1.results.0.id'], ['import', [at('Only same')], null], ['images:getCounts'], ['folders:getAll'],
    ['images:trash', '$1.results.0.id'], ['import', [at('loose/same again.png')], '$0.id'], ['images:query', {}, 0, 0], ['import', [at('loose/SHOUT.PNG')], null],
  ];
  const addresses = ['/a.png', '/photo', '/pic.avif', '/gone.png', '/my%20pic%2Fname.php', '/', '/nothing', '/moved', '/packed.png', '/bad%zz.png', '/round', '/UPPER.PNG?w=2#x', '/page.html', '/trail/', '/a.png']
    .map((p) => ['import:address', site + p, null]);
  addresses.push(...[
    'ftp://x/y.png', 'file:///etc/hosts', '  ', 'http://', 'http://127.0.0.1:1/x.png', `  ${site.replace('http', 'HTTP')}/photo `, `data:image/png;base64,${d1}`, `data:IMAGE/GIF;BASE64,${d2}`, `data:image/x-odd;base64,${d3}`,
    `data:image/png;base64,${d4.replace(/\+/g, '-').replace(/\//g, '_').replace(/=/g, '')}`, `data:image/png;base64,${d5.slice(0, 20)} ${d5.slice(20)}`, `data:image/png;base64,${d5}\n${d5}`, 'data:image/svg+xml,%3Csvg%20xmlns%3D%22http%3A%2F%2Fwww.w3.org%2F2000%2Fsvg%22%20width%3D%2212%22%20height%3D%229%22%2F%3E',
    'data:image/svg+xml;charset=utf-8,<svg/>', 'data:,x', 'data:image/png', 'data:image/png;base64,', 'data:text/plain,%zz', 'data:text/plain,%ff',
  ].map((u) => ['import:address', u, null]));
  const pastes = [[d5, 'pasted.png'], [d6, 'no extension'], [d6, 'again.jpg'], [d3, 'odd.avif'], [d2, '.png'], [d1, 'a/b.webp'], ['', 'empty.png']].map(([b, n]) => ['import:bytes', b, n, null]);
  const sheets = films.flatMap((f) => [['video:length', f], ['video:sheet', f, null]]);
  for (const [n, ms] of [['wide.mp4', 3000], ['tall.mov', 1300], ['odd.m4v', 7700], ['odd.m4v', 20000], ['one frame.mp4', 100], ['turned.mp4', 3000], ['red-then-blue.mp4', 2000], ['cut.mp4', 7700]]) sheets.push(['video:sheet', at('films', n), ms]);
  const words = [{ phase: 'scan' }, { phase: 'import', current: 0, total: 0 }, { phase: 'import', current: 2, total: 9 }].map((s) => ['status', s]);
  for (const imported of [0, 1, 3]) for (const duplicates of [0, 2]) for (const failed of [0, 1, 2]) for (const foldersCreated of [0, 1, 2]) for (const emptySources of [0, 1]) words.push(['status', { phase: 'done', imported, duplicates, failed, foldersCreated, emptySources }]);
  for (const ms of [null, 0, -5, 1, 499, 500, 1500, 59499, 59500, 61000, 3599500, 3723450]) words.push(['duration', ms]);

  await Promise.all([
    both('everything dropped at once', null, drops), both('each thing dropped by itself', null, each), both('loose files', null, [['import', loose, null], ...loose.map((f) => ['import', [f], null])]),
    both('videos', null, [['import', films, null], ['import', [at('films')], null]]), both('duplicates and the Trash', null, back), both('addresses', null, addresses), both('pasted', null, pastes),
    both('contact sheets', null, sheets), both('wording', null, words), ...(given ? [both(`everything in ${path.basename(given)}`, null, [['import', [given], null]])] : []),
  ]);
  server.close();

  // Better than 1.6.0, which reads names in zips made by macOS as if they were from DOS.
  const [zipped, boards] = await rustRun(copy(null, 'unmarked'), [['import', [at('Unmarked.zip')], null], ['folders:getAll']]);
  const right = zipped.results[0].filename === '名前.png' && boards.some((b) => b.name === 'Café ünï' || b.name === 'Unmarked');
  if (!right) problems.count++;
  console.log(`${right ? '✓' : '✗'} names in a macOS zip are read properly: ${zipped.results[0].filename}, ${boards.map((b) => b.name).join(' and ')}`);
  if (fs.existsSync('/tmp/muse-parity-out.png')) console.log('✗ a zip wrote outside its folder');
});
