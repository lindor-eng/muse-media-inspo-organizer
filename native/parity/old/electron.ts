// Stands in for Electron, so 1.6.0's own code can run without a window.
const nothing = () => undefined;

export const app = {
  isPackaged: false,
  getPath: () => process.env.MUSE_USER_DATA_DIR,
  getAppPath: () => process.env.MUSE_REPO,
  getVersion: () => '1.6.0',
  on: nothing,
};
export const BrowserWindow = { getAllWindows: () => [], getFocusedWindow: () => null };
export const clipboard = { writeImage: nothing, writeText: nothing };
export const nativeImage = { createFromPath: () => ({ isEmpty: () => true }), createFromBuffer: () => ({ isEmpty: () => true }) };
export const safeStorage = { isEncryptionAvailable: () => false };
export const ipcMain = { handle: nothing, on: nothing };
export const dialog = {};
export const shell = {};
export const powerMonitor = { on: nothing };
