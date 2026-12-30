// Imports the same things with 1.6.0's own code and with the Rust core, then compares the results,
// what was shown, the database, and every file stored, byte for byte.
//   node parity/import.mjs [<folder of pictures and videos>]
import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import http from 'node:http';
import path from 'node:path';
import { createRequire } from 'node:module';
import { gzipSync } from 'node:zlib';
import { both, compare, copy, problems, repo, rustRun, work } from './common.mjs';

const require = createRequire(path.join(repo, 'package.json'));
const sharp = require('sharp');
const given = process.argv[2] && path.resolve(process.argv[2]);
const ffmpeg = path.join(repo, 'resources/ffmpeg/ffmpeg');
const drop = path.join(work, 'drop');

let made = 0;
/** Each different, so none is a duplicate unless meant to be. */
async function picture(file, w = 60, h = 40) {
  const n = ++made;
  const data = Buffer.from(Array.from({ length: w * h * 3 }, (_, i) => (i * 7 + n * 31 + ((i >> 5) * n)) & 255));
  fs.mkdirSync(path.dirname(file), { recursive: true });
  const image = sharp(data, { raw: { width: w, height: h, channels: 3 } });
  const type = path.extname(file).slice(1).toLowerCase();
  fs.writeFileSync(file, await image.toFormat({ jpg: 'jpeg', tif: 'tiff' }[type] ?? type).toBuffer());
  return file;
}

/** Python can write zips no careful program would. */
const zip = (file, script) => execFileSync('/usr/bin/python3', ['-I', '-W', 'ignore', '-c', `
import sys, zipfile, stat
z = zipfile.ZipFile(sys.argv[1], 'w', zipfile.ZIP_DEFLATED)
def add(name, data, mode=0o644, how=zipfile.ZIP_DEFLATED):
    i = zipfile.ZipInfo(name, (2024, 1, 2, 3, 4, 6)); i.external_attr = (mode | stat.S_IFREG) << 16; i.compress_type = how; z.writestr(i, data)
def folder(name):
    i = zipfile.ZipInfo(name); i.create_system = 3; i.external_attr = (stat.S_IFDIR | 0o755) << 16; z.writestr(i, b'')
def link(name, to):
    i = zipfile.ZipInfo(name); i.create_system = 3; i.external_attr = (stat.S_IFLNK | 0o777) << 16; z.writestr(i, to)
read = lambda f: open(f, 'rb').read()
${script}
z.close()`, file, drop]);

async function make() {
  const at = (...p) => path.join(drop, ...p);
  for (const type of ['jpg', 'jpeg', 'png', 'gif', 'webp', 'tiff', 'tif']) await picture(at('loose', `Picture one.${type}`), 500, 300);
  await picture(at('loose', 'SHOUT.PNG'));
  await picture(at('loose', 'two.dots.png'));
  await picture(at('loose', 'Ünï 名前 🎨.png'));
  fs.writeFileSync(at('loose/vector.svg'), '<svg xmlns="http://www.w3.org/2000/svg" width="80" height="50"><rect width="80" height="50" fill="#e63"/></svg>');
  fs.writeFileSync(at('loose/broken.svg'), '<svg nope');
  fs.writeFileSync(at('loose/broken.png'), 'not a picture');
  fs.writeFileSync(at('loose/nothing.jpg'), '');
  fs.writeFileSync(at('loose/flat.bmp'), execFileSync(ffmpeg, ['-nostdin', '-loglevel', 'error', '-i', at('loose/SHOUT.PNG'), '-f', 'image2', '-vcodec', 'bmp', '-']));
  fs.writeFileSync(at('loose/words.txt'), 'hello');
  fs.copyFileSync(at('loose/SHOUT.PNG'), at('loose/same again.png'));
  fs.utimesSync(at('loose/SHOUT.PNG'), 1700000000.1236, 1600000000.9996);

  await picture(at('Refs/a.png')); await picture(at('Refs/Deep/b.jpg')); await picture(at('Refs/Deep/ Spaced /c.png')); await picture(at('Refs/.hidden/d.png')); await picture(at('Refs/._a.png')); await picture(at('Refs/__MACOSX/e.png'));
  await picture(at('Refs/Z.png')); await picture(at('Refs/B.png')); await picture(at('Refs/10.png')); await picture(at('Refs/9.png'));
  fs.mkdirSync(at('Refs/Nothing here')); fs.writeFileSync(at('Refs/readme.md'), 'x');
  fs.symlinkSync(at('Refs'), at('Refs/loop')); fs.symlinkSync(at('loose/two.dots.png'), at('Refs/linked.png'));
  fs.symlinkSync(at('Refs/Deep'), at('Link to deep'));
  fs.mkdirSync(at('Empty')); fs.mkdirSync(at('Only same')); fs.copyFileSync(at('loose/SHOUT.PNG'), at('Only same/x.png'));
  let deep = at('Bottomless'); for (let i = 0; i < 27; i++) { deep = path.join(deep, `${i}`); await picture(path.join(deep, 'here.png'), 8, 8); }

  const extra = at('extra'); for (let i = 0; i < 16; i++) await picture(path.join(extra, `${i}.png`));
  const png = (n) => `read(sys.argv[2] + '/extra/${n}.png')`;
  zip(at('Wrapped.zip'), `add('Holder/in.png', ${png(0)}); add('Holder/Sub/in.png', ${png(1)}); add('__MACOSX/Holder/._in.png', b'x'); add('.DS_Store', b'x')`);
  zip(at('Flat pack.ZIP'), `add('one.png', ${png(2)}); add('Sub/two.png', ${png(3)}, how=zipfile.ZIP_STORED); add('note.txt', b'x')`);
  zip(at('Two tops.zip'), `add('A/one.png', ${png(4)}); folder('B/'); add('B/notes.txt', b'x')`);
  zip(at('inner.zip'), `add('Wrap/deep.png', ${png(5)})`);
  zip(at('Nested.zip'), `add('first.png', ${png(6)}); add('inner pack.zip', read(sys.argv[2] + '/inner.zip'))`);
  zip(at('Escapes.zip'), `add('fine.png', ${png(7)}); add('../../out.png', ${png(8)})`);
  zip(at('Absolute.zip'), `add('fine.png', ${png(7)}); add('/tmp/muse-parity-out.png', ${png(8)})`);
  zip(at('Linked.zip'), `add('real/fine.png', ${png(9)}); link('also', 'real'); link('pic.png', '/etc/hosts')`);
  zip(at('Link out.zip'), `add('fine.png', ${png(10)}); link('out', '/tmp'); add('out/muse-parity-out.png', ${png(11)})`);
  zip(at('Accents.zip'), `add('Café ünï/名前.png', ${png(12)})`);
  zip(at('Backslash.zip'), `add('Folder\\\\\\\\pic.png', ${png(13)})`);
  zip(at('No pictures.zip'), `add('a.txt', b'x')`);
  zip(at('Empty.zip'), '');
  fs.writeFileSync(at('Broken.zip'), fs.readFileSync(at('Nested.zip')).subarray(0, 300));
  // Finder leaves names in UTF-8 without saying so; and a wrong checksum that 1.6.0 lets pass.
  fs.copyFileSync(at('Accents.zip'), at('Unmarked.zip')); let raw = fs.readFileSync(at('Unmarked.zip'));
  for (const [sig, flags] of [['PK\x03\x04', 6], ['PK\x01\x02', 8]]) { const i = raw.indexOf(sig, 0, 'latin1'); raw.writeUInt16LE(raw.readUInt16LE(i + flags) & ~0x800, i + flags); }
  fs.writeFileSync(at('Unmarked.zip'), raw);
  zip(at('Bad sum.zip'), `add('sum.png', ${png(14)}); add('after.png', ${png(15)})`); raw = fs.readFileSync(at('Bad sum.zip'));
  for (const [sig, crc] of [['PK\x03\x04', 14], ['PK\x01\x02', 16]]) { const i = raw.indexOf(sig, 0, 'latin1'); raw[i + crc] ^= 5; }
  fs.writeFileSync(at('Bad sum.zip'), raw);
  fs.writeFileSync(at('Export.muse'), 'zip'); fs.mkdirSync(at('Folder.muse')); await picture(at('Folder.muse/in.png'));

  const film = (name, size, length, ...more) => execFileSync(ffmpeg, ['-nostdin', '-loglevel', 'error', '-f', 'lavfi', '-i', `testsrc2=size=${size}:rate=10:duration=${length}`, ...more, '-y', at('films', name)]);
  fs.mkdirSync(at('films'));
  const h264 = ['-c:v', 'libx264', '-pix_fmt', 'yuv420p'];
  film('wide.mp4', '640x360', 3, ...h264); film('tall.mov', '300x500', 1.3, ...h264); film('one frame.mp4', '200x200', 0.1, ...h264);
  film('odd.m4v', '322x242', 7.7, ...h264); film('large.mp4', '1920x1080', 0.6, ...h264);
  execFileSync(ffmpeg, ['-nostdin', '-loglevel', 'error', '-display_rotation', '90', '-i', at('films/wide.mp4'), '-c', 'copy', '-y', at('films/turned.mp4')]);
  fs.copyFileSync(path.join(repo, 'native/spike/tests/red-then-blue.mp4'), at('films/red-then-blue.mp4'));
  fs.writeFileSync(at('films/broken.mp4'), 'not a film'); fs.writeFileSync(at('films/empty.mov'), '');
  const whole = fs.readFileSync(at('films/odd.m4v')); fs.writeFileSync(at('films/cut.mp4'), whole.subarray(0, whole.length * 0.6));
}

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
  await make();
  const names = fs.readdirSync(drop).filter((n) => !['extra', 'inner.zip', 'Unmarked.zip'].includes(n));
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
