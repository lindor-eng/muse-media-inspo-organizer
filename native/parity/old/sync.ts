// Where scripts/verify-sync.harness.ts makes an engine, it gets 1.6.0's or the Rust one, as
// MUSE_RUST says. Both are used the same way.
import { spawn } from 'node:child_process';
import { EventEmitter } from 'node:events';
import path from 'node:path';
import { createInterface } from 'node:readline';
import { SyncEngine, type EngineOptions } from '../../../src/main/sync/engine';
import type { Discovery, FoundPeer } from '../../../src/main/sync/discovery';

class RustEngine extends EventEmitter {
  listeningPort = 0;
  private child;
  private last = 0;
  private waiting = new Map<number, () => void>();
  private looking = new Map<number, Discovery>();

  constructor(opts: EngineOptions) {
    super();
    this.child = spawn(process.env.MUSE_SYNC!, [path.dirname(opts.configFile), opts.defaultName()], { stdio: ['pipe', 'pipe', 'inherit'] });
    this.child.on('exit', (code) => { if (code) { console.log(`FAIL  ${opts.defaultName()}'s engine ended with ${code}`); process.exit(1); } });
    createInterface(this.child.stdout).on('line', (line) => {
      const said = JSON.parse(line);
      if (said.id !== undefined) {
        this.listeningPort = said.port ?? 0;
        this.waiting.get(said.id)?.();
        this.waiting.delete(said.id);
      } else if (said.log) opts.log?.(said.log);
      else if (said.state) this.emit('state', said.state);
      else if (said.synced) this.emit('synced', said.synced);
      else if (said.libraryChanged) this.emit('libraryChanged');
      else if (said.look) {
        const discovery = opts.createDiscovery();
        const tell = (what: unknown) => this.send({ do: 'seen', by: said.look, with: what });
        discovery.on('up', (peer: FoundPeer) => tell(peer));
        discovery.on('down', tell);
        this.looking.set(said.look, discovery);
      } else if (said.advertise) this.looking.get(said.advertise)?.advertise(said.port, said.about);
      else if (said.leave) this.looking.get(said.leave)?.stop();
    });
  }

  private send(what: unknown): void {
    if (this.child.stdin.writable) this.child.stdin.write(`${JSON.stringify(what)}\n`);
  }
  private ask(what: string, given: unknown = null): Promise<void> {
    const id = (this.last += 1);
    this.send({ id, do: what, with: given });
    return new Promise((done) => this.waiting.set(id, done));
  }

  start = () => this.ask('start');
  setEnabled = (on: boolean) => this.ask('setEnabled', on);
  setName = (name: string) => this.ask('setName', name);
  syncNow = () => this.ask('syncNow');
  nudge = () => this.ask('nudge');
  leave = () => this.ask('leave');
  pair = (device: string) => this.ask('pair', device);
  confirmPair = () => this.ask('confirmPair');
  cancelPair = () => this.ask('cancelPair');
  respondToPair = (session: string, allow: boolean) => this.ask('respondToPair', [session, allow]);
  addPeer = (peer: FoundPeer) => this.ask('addPeer', peer);
  stop = async () => { await this.ask('stop'); this.child.stdin.end(); };
}

export function makeEngine(opts: EngineOptions): SyncEngine {
  const rust = (process.env.MUSE_RUST ?? '').split(',').includes(opts.defaultName());
  return rust ? (new RustEngine(opts) as unknown as SyncEngine) : new SyncEngine(opts);
}
