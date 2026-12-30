// Files to import: every kind Muse takes, and the awkward ones.
import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { createRequire } from 'node:module';
import { repo, work } from './common.mjs';

const sharp = createRequire(path.join(repo, 'package.json'))('sharp');
const ffmpeg = path.join(repo, 'resources/ffmpeg/ffmpeg');
export const drop = path.join(work, 'drop');

let made = 0;
/** Each different, so none is a duplicate unless meant to be. */
export async function picture(file, w = 60, h = 40) {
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

/** Fills `drop`, and says what's to be dropped from it. */
export async function make() {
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
  return fs.readdirSync(drop).filter((n) => !['extra', 'inner.zip', 'Unmarked.zip'].includes(n));
}
