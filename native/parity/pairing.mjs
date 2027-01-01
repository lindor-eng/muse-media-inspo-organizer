// Pairs two copies of the app through their own hidden windows, on this computer only, and checks
// the libraries come out the same. Usage: node parity/pairing.mjs <folder of pictures> <folder for results>
import { spawn } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import readline from 'node:readline';
import { bundle, copy, dump, native, old, rustRun, work } from './common.mjs';
import { click, key, text, wait } from './scenes.mjs';

const [pictures, out] = process.argv.slice(2).map((p) => path.resolve(p));
fs.mkdirSync(out, { recursive: true });
let failed = 0;
const check = (what, ok, more = '') => { if (!ok) failed++; console.log(`${ok ? '✓' : '✗'} ${what}${ok ? '' : ` ${more}`}`); };

function open(dir, name) {
  const app = spawn(path.join(native, 'target/release/muse'), [], { env: { ...process.env, TMPDIR: work, MUSE_USER_DATA_DIR: dir, MUSE_DRIVE: '1', MUSE_SYNC_AT: '127.0.0.1', MUSE_OLLAMA: 'http://127.0.0.1:1', MUSE_RESOURCES: '/nowhere', MUSE_CAPTURE_PORT: '0' } });
  const lines = readline.createInterface({ input: app.stdout })[Symbol.asyncIterator]();
  let said = '';
  app.stderr.on('data', (d) => { said += d; });
  const hear = async () => {
    const { value, done } = await lines.next();
    if (done) throw new Error(`${name} stopped: ${said.slice(-2000)}`);
    return JSON.parse(value);
  };
  const ready = hear();
  return {
    said: () => said,
    /** As when its computer loses its power, or its network: it says nothing to anyone. */
    lose: () => new Promise((go) => { app.on('close', go); app.kill('SIGKILL'); }),
    does: async (...steps) => {
      await ready;
      for (const step of steps.flat()) {
        app.stdin.write(`${JSON.stringify(step)}\n`);
        const { error } = await hear();
        if (error) throw new Error(`${name}: ${error}`);
      }
    },
    shot: (what) => ({ do: 'shot', to: path.join(out, `pairing-${what}-${name}.png`) }),
    close: () => new Promise((go) => { app.on('close', go); app.stdin.end('{"do":"quit"}\n'); setTimeout(() => app.kill('SIGKILL'), 5000).unref(); }),
  };
}

const [dirA, dirB] = ['one', 'two'].map((name) => copy(null, name));
const files = fs.readdirSync(pictures).filter((f) => /\.(jpe?g|png)$/i.test(f)).sort().map((f) => path.join(pictures, f));
await Promise.all([bundle(path.join(native, 'parity/old/library.ts'), old), rustRun(dirA, [['import', files.slice(0, 6)], ['folders:create', 'From one']]), rustRun(dirB, [['import', files.slice(4, 9)], ['folders:create', 'From two']])]);
let [a, b] = [open(dirA, 'one'), open(dirB, 'two')];
const both = (...steps) => Promise.all([a, b].map((app) => app.does(...steps)));
const shots = (what) => Promise.all([a, b].map((app) => app.does(app.shot(what))));
const saved = (dir) => JSON.parse(fs.readFileSync(path.join(dir, 'sync.json'), 'utf-8'));
try {
  // Past the AI's setup, to Settings › Sync, and on.
  await both(wait(1500), click(700, 563), wait(300), click(186, 24), wait(300), click(310, 219), wait(300), click(1071, 261), wait(1200));
  await Promise.all([[a, 'One'], [b, 'Two']].map(([app, name]) => app.does(click(980, 321), wait(100), { do: 'key', key: 'cmd-a' }, text(name), key('enter'), wait(300))));
  await both(wait(3500));
  await shots('nearby');
  check('names are kept', saved(dirA).name === 'One' && saved(dirB).name === 'Two', `${saved(dirA).name}, ${saved(dirB).name}`);
  await a.does(click(1060, 425), wait(1200));
  await b.does(wait(300));
  await shots('asked');
  await a.does(click(840, 563), wait(300), a.shot('matched'));
  await b.does(click(865, 551), wait(500));
  await both(wait(4000));
  await shots('paired');
  await a.does(click(870, 472), wait(500));
  await shots('synced');
  const [x, y] = await Promise.all([dirA, dirB].map((dir) => dump(copy(dir, 'as it is'))));
  const names = (d) => d.rows.folders.map((f) => f.name).sort().join();
  const hashes = (d) => d.rows.images.map((i) => i.hash).sort().join();
  check('both have every picture', x.rows.images.length === 9 && hashes(x) === hashes(y), `${x.rows.images.length} and ${y.rows.images.length}`);
  check('both have every board', names(x) === names(y) && names(x).includes('From one') && names(x).includes('From two'), names(x));
  // One goes without a word, both libraries change, and it comes back.
  await b.lose();
  await Promise.all([rustRun(dirA, [['folders:create', 'Made while two was away']]), rustRun(dirB, [['folders:create', 'Made while away']])]);
  await a.does(wait(7000), a.shot('away'));
  b = open(dirB, 'two');
  await b.does(wait(1500), click(700, 563), wait(5000));
  await a.does(a.shot('back'));
  const [p, q] = await Promise.all([dirA, dirB].map((dir) => dump(copy(dir, 'once back'))));
  check('what each did meanwhile gets to the other', names(p) === names(q) && names(p).includes('Made while away') && names(p).includes('Made while two was away'), `${names(p)} and ${names(q)}`);
  const before = a.said().length;
  await a.does({ do: 'wake' }, wait(4000));
  check('it looks for changes after waking', a.said().slice(before).includes('checking for changes after waking'), a.said().slice(before));
  await b.does(click(186, 24), wait(300), click(310, 219), wait(500));
  await a.does(click(1025, 710), wait(300), click(1050, 710), wait(1500), a.shot('left'));
  await b.does(wait(200), b.shot('left'));
  await b.does(click(1071, 261), wait(800), b.shot('off'));
  check('leaving forgets the other', !JSON.stringify(saved(dirA)).includes('"Two"'), JSON.stringify(saved(dirA)).slice(0, 400));
  check('the switch turns it off', saved(dirB).enabled === false, JSON.stringify(saved(dirB)).slice(0, 400));
} catch (e) {
  check('ran', false, e.message);
} finally {
  await Promise.all([a.close(), b.close()]);
  for (const app of [a, b]) for (const line of app.said().split('\n')) if (/panicked|^\[error\]/.test(line)) check('nothing went wrong', false, line);
  fs.rmSync(work, { recursive: true, force: true });
}
process.exitCode = failed ? 1 : 0;
