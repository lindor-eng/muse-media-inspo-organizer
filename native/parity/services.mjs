// What Muse talks to: the browser extension, its Ollama, and its releases.
//   node parity/services.mjs [extension|ollama|releases|notes]
import { createHash } from 'node:crypto';
import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import http from 'node:http';
import net from 'node:net';
import path from 'node:path';
import { createRequire } from 'node:module';
import { both, compare, differences, problems, repo, rustRun, copy, tidy, work } from './common.mjs';
import { picture } from './model.mjs';

const sharp = createRequire(path.join(repo, 'package.json'))('sharp');
const check = (what, fine, seen) => {
  if (!fine) problems.count++;
  console.log(`${fine ? '✓' : '✗'} ${what}${fine ? '' : `: ${JSON.stringify(seen)?.slice(0, 600)}`}`);
};
const freePort = () => new Promise((done) => { const s = net.createServer().listen(0, '127.0.0.1', () => { const { port } = s.address(); s.close(() => done(port)); }); });
const sides = async (make) => ({ old: await make('old'), rust: await make('rust') });
const listening = async (port) => {
  for (let n = 0; n < 500; n++) {
    if (await new Promise((done) => { const s = net.connect(port, '127.0.0.1', () => { s.destroy(); done(true); }).on('error', () => done(false)); })) return;
    await new Promise((r) => setTimeout(r, 20));
  }
  throw new Error(`nothing listens on ${port}`);
};

// ---- The browser extension

/** What comes back that a browser would notice. */
function send(port, { method = 'GET', url = '/v1/status', headers = {}, body }) {
  return new Promise((done, fail) => {
    const req = http.request({ timeout: 10_000, host: '127.0.0.1', port, method, path: url, headers, agent: false }, (res) => {
      const pieces = [];
      res.on('data', (d) => pieces.push(d));
      res.on('end', () => {
        const text = Buffer.concat(pieces).toString();
        let said = text;
        try { said = JSON.parse(text); } catch { /* as it is */ }
        if (said.version) said.version = 'a version';
        const told = Object.fromEntries(Object.entries(res.headers).filter(([k]) => /^(access|content-type)/.test(k)));
        done([res.statusCode, told, said]);
      });
    });
    req.on('timeout', () => req.destroy(Object.assign(new Error('no answer'), { code: 'no answer' })));
    req.on('error', fail);
    req.end(body);
  });
}

async function extension() {
  const id = execFileSync('node', ['-e', `
    const key = JSON.parse(require('fs').readFileSync(${JSON.stringify(path.join(repo, 'browser-extension/manifest.json'))})).key;
    process.stdout.write([...require('crypto').createHash('sha256').update(Buffer.from(key, 'base64')).digest('hex').slice(0, 32)].map((c) => String.fromCharCode(97 + parseInt(c, 16))).join(''))`], { encoding: 'utf-8' });
  const origin = `chrome-extension://${id}`;
  const file = async (n, type) => fs.readFileSync(await picture(n, path.join(work, 'web', `p${n}.${type}`)));
  const [png, jpg, webp] = await Promise.all([file(1, 'png'), file(2, 'jpg'), file(3, 'webp')]);
  const avif = await sharp(await file(4, 'png')).avif().toBuffer();
  const film = fs.readFileSync(path.join(repo, 'native/spike/tests/red-then-blue.mp4'));
  const capture = (name, type, body, more = {}) => ({ method: 'POST', url: `/v1/capture${name === null ? '' : `?filename=${encodeURIComponent(name)}`}`, body, headers: { origin, 'x-muse-capture': '1', ...(type === null ? {} : { 'content-type': type }), ...more } });
  const asks = [
    {}, { headers: { origin } }, { headers: { origin: 'https://example.com' } }, { headers: { host: 'example.com' } }, { headers: { host: 'localhost:PORT' } }, { headers: { host: '127.0.0.1:1' } },
    { url: '/v1/status?x=1' }, { url: '/' }, { url: '/', headers: { origin } }, { method: 'POST' }, { method: 'PUT', url: '/v1/capture', headers: { origin } }, { url: '/v1/capture', headers: { origin } },
    { method: 'OPTIONS', url: '/v1/capture', headers: { origin } }, { method: 'OPTIONS', url: '/v1/capture', headers: { origin: 'null' } }, { method: 'OPTIONS', url: '/v1/capture' }, { method: 'OPTIONS', headers: { origin, host: 'example.com' } },
    capture('a.png', 'image/png', png, { origin: 'https://example.com' }), capture('a.png', 'image/png', png, { origin: `chrome-extension://${'a'.repeat(32)}` }), capture('a.png', 'image/png', png, { 'x-muse-capture': '0' }),
    { ...capture('a.png', 'image/png', png), headers: { origin, 'content-type': 'image/png' } },
    capture('a.png', 'image/png', png), capture('again.png', 'image/png', png), capture('a.png', 'image/png', ''),
    // Named as something else, as nothing, or not named at all.
    capture('photo.png', 'image/jpeg', jpg), capture('download', 'image/webp; charset=utf-8', webp), capture(null, 'IMAGE/JPEG', await file(5, 'jpg')), capture('/x/y/a:b*?"c.jpeg', 'image/jpeg', await file(6, 'jpg')),
    capture('pic.avif', 'image/avif', avif), capture('pic', 'application/octet-stream', await file(8, 'png')), capture('pic.gif', null, await file(9, 'png')), capture('pic', '', await file(10, 'webp')),
    capture('clip', 'video/mp4', film), capture('clip.webm', 'video/webm', Buffer.from('x')), capture('page.html', 'text/html', Buffer.from('<p>')), capture('page', null, Buffer.from('<p>')), capture('bad.png', 'image/png', Buffer.from('not a picture')),
    capture(`${'n'.repeat(200)}.png`, 'image/png', await file(11, 'png')), capture('名前 🎨.png', 'image/png', await file(12, 'png')), capture('', 'image/png', await file(13, 'png')), capture('///', 'image/png', await file(14, 'png')), capture('.png', 'image/png', await file(15, 'png')),
    capture('big.png', 'image/png', undefined, { 'content-length': String(512 * 1024 * 1024 + 1) }),
  ];
  const ports = await sides(freePort);
  const env = await sides((side) => ({ MUSE_PORT: String(ports[side]), MUSE_RESOURCES: repo }));
  const heard = { old: [], rust: [] };
  const talk = async (side, dir) => {
    const port = ports[side];
    await listening(port);
    // One after another, so both import them in the same order.
    for (const ask of asks) {
      const headers = { ...ask.headers };
      if (headers.host) headers.host = headers.host.replace('PORT', port);
      heard[side].push(await send(port, { ...ask, headers }).catch((err) => err.code));
    }
    fs.writeFileSync(path.join(dir, 'asked'), '');
    // Switched off, then on.
    for (let n = 0; n < 500 && !fs.existsSync(path.join(dir, 'library/off')); n++) await new Promise((r) => setTimeout(r, 20));
  };
  await both('the extension', null, [
    ['folders:create', 'Captures', null], ['preferences:set', { captureFolderId: '$0.id', describeImports: false }],
    ['app:start'], ['test:pause', 300], ['app:listening'], ['test:until', '@/asked'], ['app:events'], ['images:getCounts'],
    ['preferences:set', { acceptCaptures: false }], ['test:pause', 100], ['app:listening'], ['preferences:set', { acceptCaptures: true }], ['test:pause', 200], ['app:listening'],
    ['sync:state'], ['sync:setName', ' Studio '], ['sync:state'], ['extension:id'], ['extension:install'], ['app:libraryInfo'], ['app:stop'], ['app:listening'],
  ], { env, meanwhile: async (a, b) => {
    fs.mkdirSync(path.join(a, 'library'), { recursive: true });
    for (const dir of [a, b]) { fs.mkdirSync(path.join(dir, 'library'), { recursive: true }); fs.writeFileSync(path.join(dir, 'library/off'), ''); }
    await Promise.all([talk('old', a), talk('rust', b)]);
    asks.forEach((ask, n) => {
      const found = differences(tidy(heard.old[n], new Set()), tidy(heard.rust[n], new Set()));
      if (found.length) check(`${ask.method ?? 'GET'} ${ask.url ?? ''} ${JSON.stringify(ask.headers)}`, false, found);
    });
    const kinds = heard.old.reduce((n, [status]) => ({ ...n, [status]: (n[status] ?? 0) + 1 }), {});
    console.log(`✓ the extension: ${asks.length} requests compared, answered ${JSON.stringify(kinds)}`);
  } });
  const folder = (dir) => execFileSync('sh', ['-c', 'cd "$1" && find . -type f | sort | xargs shasum', 'sh', dir], { encoding: 'utf-8' });
  const [theirs, ours, original] = [path.join(work, 'the-extension-old/browser-extension'), path.join(work, 'the-extension-rust/browser-extension'), path.join(repo, 'browser-extension')].map(folder);
  check('the extension is copied', ours === original && ours === theirs, ours);
}

// ---- Ollama

const fake = `#!/usr/bin/env node
const fs = require('fs'), http = require('http'), path = require('path');
const mode = fs.readFileSync(path.join(__dirname, 'mode'), 'utf-8');
const note = (what) => fs.appendFileSync(path.join(__dirname, 'notes'), what + '\\n');
note(['started', ...process.argv.slice(2), path.basename(process.env.OLLAMA_MODELS), fs.existsSync(process.env.OLLAMA_MODELS), /^127\\.0\\.0\\.1:\\d+$/.test(process.env.OLLAMA_HOST)].join(' '));
process.on('SIGTERM', () => { note('stopped'); process.exit(0); });
if (mode === 'dies') { console.error('Error: no space left'); process.exit(3); }
setTimeout(() => http.createServer((req, res) => {
  let body = ''; req.on('data', (d) => { body += d; }); req.on('end', async () => {
    if (req.url === '/api/tags') return res.end(JSON.stringify({ models: [{ name: 'qwen3-vl:8b-instruct' }, { name: 'nomic-embed-text:latest' }, { name: 'other:1b' }] }));
    if (req.url !== '/api/pull') { res.statusCode = 404; return res.end(); }
    note(body);
    const { model } = JSON.parse(body);
    if (model === 'refused') { res.statusCode = 500; return res.end('no such model'); }
    const lines = ['{"status":"pulling manifest"}', '{"status":"pulling abc","digest":"abc","total":100}', '{"status":"pulling abc","digest":"abc","total":100,"completed":40}', '', 'nonsense', '{"status":"pulling é東"}'];
    if (model === 'broken') lines.push('{"error":"max retries exceeded"}'); else lines.push('{"status":"success"}');
    // Cut in the middle of lines and of characters.
    const all = Buffer.from(lines.join('\\n'));
    for (let i = 0; i < all.length; i += 17) { res.write(all.subarray(i, i + 17)); await new Promise((r) => setTimeout(r, 2)); }
    res.end();
  });
}).listen(new URL(process.env.MUSE_OLLAMA).port, '127.0.0.1'), 400);
`;

async function engine(name, mode, ops, { executable = 0o644 } = {}) {
  const ports = await sides(freePort);
  const dirs = await sides((side) => path.join(work, `engine-${name}-${side}`));
  for (const dir of Object.values(dirs)) {
    fs.mkdirSync(path.join(dir, 'ollama'), { recursive: true });
    fs.writeFileSync(path.join(dir, 'ollama/mode'), mode);
    if (mode === 'missing') continue;
    // Both need the permission they've lost.
    for (const program of ['ollama', 'llama-server']) fs.writeFileSync(path.join(dir, 'ollama', program), mode === 'garbage' ? '\0\0\0\0garbage' : fake, { mode: executable });
  }
  const env = await sides((side) => ({ MUSE_OLLAMA: `http://127.0.0.1:${ports[side]}`, MUSE_RESOURCES: dirs[side], MUSE_PACKAGED: '1' }));
  await both(name, null, ops, { env });
  await new Promise((r) => setTimeout(r, 200));
  const notes = Object.values(dirs).map((dir) => { try { return fs.readFileSync(path.join(dir, 'ollama/notes'), 'utf-8'); } catch { return ''; } });
  if (mode !== 'missing' && mode !== 'garbage') check(`${name}: started and asked the same`, notes[0] && notes[0] === notes[1], notes);
  if (mode === 'works') check(`${name}: the others it needs are repaired`, Object.values(dirs).every((dir) => fs.statSync(path.join(dir, 'ollama/llama-server')).mode & 0o100), null);
  return dirs;
}

async function ollama() {
  const start = ['engine:start'], status = ['engine:status'];
  await Promise.all([
    engine('Ollama', 'works', [status, ['engine:hasModel', 'other'], start, status, start, ...['other', 'other:1b', 'other:1', 'oth', 'nomic-embed-text', 'qwen3-vl', ''].map((m) => ['engine:hasModel', m]), ['engine:pull', 'nomic-embed-text'], ['engine:pull', 'refused'], ['app:stop'], ['test:pause', 300], status]),
    engine('Ollama that dies', 'dies', [start, start]),
    engine('Ollama that is garbage', 'garbage', []).then(async (dirs) => {
      const [said] = await rustRun(copy(null, 'garbage'), [start], { MUSE_RESOURCES: dirs.rust, MUSE_PACKAGED: '1' });
      check('Ollama that is garbage did not start', !said.running && /failed to start/.test(said.message), said);
    }),
    engine('Ollama that is missing', 'missing', []).then(async (dirs) => {
      const [said] = await rustRun(copy(null, 'missing'), [start], { MUSE_RESOURCES: dirs.rust, MUSE_PACKAGED: '1' });
      check('Ollama that is missing says so', !said.running && /missing from this copy/.test(said.message) && said.detail.endsWith('/ollama/ollama'), said);
    }),
  ]);
  // Better than 1.6.0, which takes this for success and carries on.
  const port = await freePort();
  const dir = path.join(work, 'broken');
  fs.mkdirSync(path.join(dir, 'ollama'), { recursive: true });
  fs.writeFileSync(path.join(dir, 'ollama/mode'), 'works');
  fs.writeFileSync(path.join(dir, 'ollama/ollama'), fake, { mode: 0o755 });
  const [, pulled] = await rustRun(copy(null, 'broken-rust'), [start, ['engine:pull', 'broken']], { MUSE_OLLAMA: `http://127.0.0.1:${port}`, MUSE_RESOURCES: dir });
  check('a download that fails part way says so', pulled.error === 'Failed to pull model: max retries exceeded' && pulled.said.length === 4, pulled);
}

// ---- Releases

async function releases() {
  const pkg = Buffer.from(Array.from({ length: 300_000 }, (_, i) => (i * 7) & 255));
  let reply;
  const seen = [];
  const server = http.createServer((req, res) => {
    seen.push([req.url, req.headers.accept, req.headers['user-agent']].join(' '));
    const which = decodeURIComponent(req.url.slice(1));
    if (which === 'pkg') return res.end(pkg);
    if (which === 'moved') { res.writeHead(302, { location: '/pkg' }); return res.end(); }
    if (which === 'lost') { res.writeHead(200, { 'content-length': pkg.length }); res.write(pkg.subarray(0, 1000)); return setTimeout(() => res.destroy(), 50); }
    reply = replies[which];
    if (!reply) { res.statusCode = which === 'limited' ? 403 : 404; return res.end('{}'); }
    res.end(typeof reply === 'string' ? reply : JSON.stringify(reply));
  });
  await new Promise((r) => server.listen(0, '127.0.0.1', r));
  const at = `http://127.0.0.1:${server.address().port}`;
  const asset = (name, size = pkg.length) => ({ name, size, browser_download_url: `${at}/pkg`, content_type: 'x' });
  const release = (more) => ({ tag_name: 'v9.1.0', name: 'Muse', body: '\n## New\n- things é\n', draft: false, prerelease: false, assets: [asset('notes.txt'), asset('Muse-9-x64.pkg'), asset('Muse-Installer-9.1.0-ARM64.PKG')], ...more });
  const replies = {
    newer: release(), older: release({ tag_name: 'v0.9' }), draft: release({ draft: true }), bare: release({ tag_name: '9.2', body: null }),
    'one-package': release({ assets: [asset('Muse.pkg')] }), 'no-package': release({ assets: [asset('a.zip')] }), 'no-size': release({ assets: [{ ...asset('Muse.pkg'), size: undefined }] }),
  };
  const checks = [...Object.keys(replies), 'none', 'limited'].map((which) => both(`a release: ${which}`, null, [['app:checkForUpdate'], ['preferences:get']], { env: { old: { MUSE_RELEASES: `${at}/${which}` }, rust: { MUSE_RELEASES: `${at}/${which}` } } }));
  const versions = ['1.6.0', 'v1.6.1', '1.10', '1.9.9', '2.0.0-beta.1', '2.0.0', '2', 'V2.0.0.1', '', 'x', '1.7x.1', ' 1.7 ', '1..3', '1.-3', '01.06'];
  await Promise.all([...checks,
    both('versions', null, versions.flatMap((a) => versions.map((b) => ['update:isNewer', a, b]))),
    both('downloading', null, [['update:download', { pkgUrl: `${at}/pkg`, size: pkg.length, filename: 'Muse 9.pkg' }], ['update:download', { pkgUrl: `${at}/moved`, size: 0, filename: 'm.pkg' }], ['update:download', { pkgUrl: `${at}/none`, size: 0, filename: 'm.pkg' }], ['update:download', { pkgUrl: `${at}/lost`, size: pkg.length, filename: 'm.pkg' }], ['update:download', { pkgUrl: 'http://127.0.0.1:1/', size: 1, filename: 'm.pkg' }]]),
  ]);
  const twice = seen.filter((s) => s.startsWith('/newer '));
  check('GitHub is asked the same way', twice.length === 2 && twice[0] === twice[1], twice);

  // At launch: after twelve seconds, only in an installed Muse, and only if it's wanted.
  const env = { MUSE_RELEASES: `${at}/newer`, MUSE_RESOURCES: '/nowhere' };
  const launch = (name, more, prefs = {}) => rustRun(copy(null, `launch-${name}`), [['preferences:set', prefs], ['app:start'], ['test:pause', 13000], ['app:events'], ['preferences:get']], { ...env, ...more });
  const [installed, developed, unwanted] = await Promise.all([launch('installed', { MUSE_PACKAGED: '1' }), launch('developed', {}), launch('unwanted', { MUSE_PACKAGED: '1' }, { checkUpdatesOnLaunch: false })]);
  check('a new version is offered at launch', installed[3].length === 1 && installed[3][0][0] === 'update' && installed[3][0][1].version === '9.1.0' && installed[4].lastUpdateCheck.latestVersion === '9.1.0', installed[3]);
  check('but not while developing, or when switched off', [developed, unwanted].every((said) => said[3].length === 0 && said[4].lastUpdateCheck === null), [developed[3], unwanted[3]]);
  server.close();
}

// ---- What a release says about itself

async function notes() {
  const bits = ['**GPU acceleration works.** The engine was missing', '# What\'s fixed', '## ⚠️ Install this one by hand (just once)', '- **Faster** scrolling', '- plain point with `code` and [a link](https://x.y)', '* starred *point* with _em_ and snake_case_name', '---', '-----',
    'Install: open the .pkg', 'To install, drag it', 'Download below', 'SHA256: abc', 'Checksummed', 'Requires macOS 14', 'Full Changelog: v1...v2', 'Built from abc', 'Installer changes. More about it.', 'Heads up: your library moves. Really!', 'heads-up — read on', 'BREAKING changes ahead', 'Breakingly quick',
    'A very long point that goes on and on, well past what could ever fit on one line of the dialog, and then some more', `**${'unbroken'.repeat(12)}**`, `Warning: ${'many words here; '.repeat(12)}`, '**Password prompt (the app is unsigned, so macOS asks).** Yes', '🎉 Party 🎊 time.', '![shot](a.png) Pictures!', '2*3*4 and *a*b* and __init__ and _x_y_', '**Same.**', '**same**', '1. First. Second.', '**', '** a ** b', '# ', '#no heading', '名前 is *新しい*。 Yes. No', 'é_word_ and *é*é', 'Version 1.6.0 is here. Good', 'ends with colon:', '- ', '-not a bullet', '  - nested **bold** later', 'one\nline then. another\nline', '❗ Look', 'line with trailing…', '(all aside)', '[x](y)', '`', '\u00a0nbsp\u00a0lead. x', '—', 'a.b.c? d', '**No (a) end (b)**', '**A**B', 'https://a.b/_c_d_'];
  let seed = 7;
  const next = (n) => { seed = (seed * 1103515245 + 12345) % 2147483648; return Math.floor((seed / 2147483648) * n); };
  const made = Array.from({ length: 1500 }, () => Array.from({ length: 1 + next(9) }, () => bits[next(bits.length)] + ['\n', '\n\n', '\r\n\r\n', '\n\n\n', '\r\n'][next(5)]).join(''));
  const real = process.env.NOTES ? JSON.parse(fs.readFileSync(process.env.NOTES, 'utf-8')) : [];
  await both('release notes', null, ['', '  \n ', ...bits, ...real, ...made].map((text) => ['update:summarize', text]));
}

const parts = { extension, ollama, releases, notes };
const wanted = process.argv.slice(2);
await compare(() => Promise.all(Object.entries(parts).filter(([name]) => !wanted.length || wanted.includes(name)).map(([, part]) => part())));
