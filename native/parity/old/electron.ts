// Stands in for Electron, so 1.6.0's own code can run without a window.
import os from 'node:os';

const nothing = () => undefined;

export const app = {
  isPackaged: Boolean(process.env.MUSE_PACKAGED),
  getPath: (name: string) => (name === 'temp' ? os.tmpdir() : process.env.MUSE_USER_DATA_DIR),
  getAppPath: () => process.env.MUSE_REPO,
  getVersion: () => '1.6.0',
  on: nothing,
};
/** Everything sent to the window. */
export const sent: [string, unknown][] = [];
const window = { webContents: { send: (channel: string, payload: unknown) => sent.push([channel, payload]) } };
export const BrowserWindow = { getAllWindows: () => [window], getFocusedWindow: () => null };
export const clipboard = { writeImage: nothing, writeText: nothing };
export const nativeImage = { createFromPath: () => ({ isEmpty: () => true }), createFromBuffer: (png: Buffer) => ({ isEmpty: () => false, png }) };
export const safeStorage = { isEncryptionAvailable: () => false };
/** What the window can ask for, besides what `ipc-handlers.ts` is given its own list for. */
export const asked = new Map<string, (...args: unknown[]) => unknown>();
export const ipcMain = { handle: (name: string, does: (...args: unknown[]) => unknown) => asked.set(name, does), on: nothing };
export const dialog = {};
export const shell = {};
export const powerMonitor = { on: nothing };
