// 1.6.0's own test of sync, scripts/verify-sync.harness.ts, with Rust in place of some or all of the
// three Macs in it.   VERBOSE=1 shows everything they log.
// Beside it, `peers` has both engines meet the same misbehaving computers, and `bonjour` has them find
// each other as they would on a network, though only on this computer. `bonjour-long` stays past when
// what's found that way has to be asked for again, which takes 3 minutes.
//   node parity/sync.mjs [rust|mixed|swapped|old|peers|bonjour|bonjour-long ...]
import { execFileSync, spawn } from 'node:child_process';
import path from 'node:path';
import { bundle, electron, native, repo, work } from './common.mjs';
import fs from 'node:fs';

const kinds = {
  rust: ['all three in Rust', 'Mac mini,MacBook Pro,Studio'],
  mixed: ['one in Rust between two of 1.6.0', 'MacBook Pro'],
  swapped: ['one of 1.6.0 between two in Rust', 'Mac mini,Studio'],
  old: ['all three 1.6.0', ''],
  peers: ['both beside each other', 'Rusty'],
  bonjour: ['Bonjour', 'Rusty,Rusty too'],
  'bonjour-long': ['Bonjour for 3 minutes', 'Rusty,Rusty too'],
};
const asked = process.argv.slice(2);
const chosen = asked.length ? asked : ['rust', 'mixed', 'swapped', 'peers', 'bonjour'];

try {
  execFileSync('cargo', ['build', '--release', '-q', '-p', 'muse-core', '--example', 'sync'], { cwd: native, stdio: 'inherit' });
  const file = path.join(work, 'sync.cjs');
  await bundle(path.join(repo, 'scripts/verify-sync.harness.ts'), file, [{
    name: 'either engine',
    transform: (code, id) => (id.endsWith('verify-sync.harness.ts')
      ? `import { makeEngine } from ${JSON.stringify(path.join(native, 'parity/old/sync.ts'))};\n${code
        .replace('new SyncEngine({', 'makeEngine({')
        // Being asked is known a moment later when it's another program that's asked.
        .replace(/^  a\.engine\.respondToPair\(.*true\);$/m, "  await expect('and the other Mac is asked', () => !!a.state?.incomingPair);\n$&")}` : null),
  }]);
  const [peers, bonjour] = [path.join(work, 'peers.cjs'), path.join(work, 'bonjour.cjs')];
  await bundle(path.join(native, 'parity/old/peers.ts'), peers);
  await bundle(path.join(native, 'parity/old/bonjour.ts'), bonjour, [{
    name: 'only here',
    transform: (code, id) => (id.endsWith('sync/discovery.ts') ? code.replace('new Bonjour({}', "new Bonjour({ interface: '127.0.0.1', bind: '0.0.0.0' }") : null),
  }]);
  const results = await Promise.all(chosen.map((kind) => new Promise((done) => {
    const child = spawn(electron, [kind === 'peers' ? peers : kind.startsWith('bonjour') ? bonjour : file], {
      cwd: repo, timeout: 240_000,
      env: { ...process.env, ELECTRON_RUN_AS_NODE: '1', NODE_PATH: path.join(repo, 'node_modules'), TMPDIR: work, MUSE_WORK: work, ...(kind.startsWith('bonjour') ? { MUSE_BONJOUR: '1' } : {}), ...(kind === 'bonjour-long' ? { MUSE_LONG: '1' } : {}), MUSE_RUST: kinds[kind][1], MUSE_SYNC: path.join(native, 'target/release/examples/sync') },
    });
    let out = '';
    for (const from of [child.stdout, child.stderr]) from.setEncoding('utf-8').on('data', (d) => { out += d; });
    child.on('close', (code) => {
      const failed = out.split('\n').filter((l) => !/^(ok |✓|everything)/.test(l) && l.trim());
      console.log(`${code === 0 ? '✓' : '✗'} ${kinds[kind][0]}: ${out.match(/^(ok|✓) /gm)?.length ?? 0} checks passed`);
      if (code !== 0 || process.env.VERBOSE) console.log((process.env.VERBOSE ? out.trim().split('\n') : failed).map((l) => `    ${l}`).join('\n'));
      done(code === 0);
    });
  })));
  process.exitCode = results.every(Boolean) ? 0 : 1;
} finally {
  fs.rmSync(work, { recursive: true, force: true, maxRetries: 20, retryDelay: 100 });
}
