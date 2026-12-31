// Runs 1.6.0 with its window hidden, doing what `parity/window.mjs` sends it a line at a time.
const { app, BrowserWindow, Menu, clipboard, dialog, ipcMain } = require('electron');
const fs = require('node:fs');
const readline = require('node:readline');

app.setPath('userData', process.env.MUSE_USER_DATA_DIR);
app.dock?.hide();
app.commandLine.appendSwitch('disable-renderer-backgrounding');

// Files being dragged out would be a real drag, with the real pointer. It lasts until `drop`.
// What someone has copied stays as it is.
clipboard.writeImage = () => {};
let carried;
const handle = ipcMain.handle.bind(ipcMain);
ipcMain.handle = (name, does) => handle(name, name === 'drag:start' ? () => new Promise((go) => { carried = go; }) : does);
require('./main.cjs');

const reply = (what) => process.stdout.write(`${JSON.stringify(what)}\n`);
const sleep = (ms) => new Promise((go) => setTimeout(go, ms));
let held = [];
let pressed = false;
let window;

const NAMED = { escape: 'Escape', enter: 'Return', left: 'Left', right: 'Right', up: 'Up', down: 'Down', backspace: 'Backspace', space: 'Space', tab: 'Tab', pagedown: 'PageDown', pageup: 'PageUp', home: 'Home', end: 'End' };

function accelerator(menu, keys) {
  for (const item of menu.items) {
    if (item.submenu) {
      const found = accelerator(item.submenu, keys);
      if (found) return found;
    } else if (item.accelerator?.toLowerCase().replace('cmdorctrl', 'cmd').replace('commandorcontrol', 'cmd').replaceAll('+', '-') === keys) return item;
  }
}

function press(key, modifiers = []) {
  const { webContents } = window;
  const keyCode = NAMED[key] ?? key;
  webContents.sendInputEvent({ type: 'keyDown', keyCode, modifiers });
  if (!NAMED[key] || key === 'enter' || key === 'space') {
    if (!modifiers.includes('cmd')) webContents.sendInputEvent({ type: 'char', keyCode: key === 'space' ? ' ' : keyCode, modifiers });
  }
  webContents.sendInputEvent({ type: 'keyUp', keyCode, modifiers });
}

/** Dragging can't be sent as input, so the page is told of it as its own code hears it. */
const drag = (type, { x = 0, y = 0, addresses = [] }) => window.webContents.executeJavaScript(`(() => {
  const data = new DataTransfer();
  data.setData('text/uri-list', ${JSON.stringify(addresses.join('\n'))} || 'https://nowhere.invalid/');
  const at = document.elementFromPoint(${x}, ${y}) ?? document.body;
  at.dispatchEvent(new DragEvent('${type}', { bubbles: true, cancelable: true, clientX: ${x}, clientY: ${y}, dataTransfer: data }));
})()`);

/** Files can only come from the browser itself. */
const dragFiles = (type, { x, y, files }) => window.webContents.debugger.sendCommand('Input.dispatchDragEvent', { type, x, y, data: { items: [], files, dragOperationsMask: 1 } });

/** One drag of the page's own from start to end, which goes on having the same data. */
const own = (type, { x, y }) => window.webContents.executeJavaScript(`(() => {
  if ('${type}' === 'dragstart') window.dragged = { data: new DataTransfer(), from: document.elementFromPoint(${x}, ${y}) };
  const at = '${type}' === 'dragend' ? window.dragged.from : document.elementFromPoint(${x}, ${y});
  at.dispatchEvent(new DragEvent('${type}', { bubbles: true, cancelable: true, clientX: ${x}, clientY: ${y}, dataTransfer: window.dragged.data }));
})()`);

/** As though it had been copied, leaving the real clipboard alone. */
const paste = ({ text, file }) => window.webContents.executeJavaScript(`(() => {
  const data = new DataTransfer();
  ${file ? `data.items.add(new File([Uint8Array.from(atob('${fs.readFileSync(file).toString('base64')}'), (c) => c.charCodeAt(0))], 'image.png', { type: 'image/png' }));` : `data.setData('text/plain', ${JSON.stringify(text)});`}
  document.activeElement.dispatchEvent(new ClipboardEvent('paste', { bubbles: true, cancelable: true, clipboardData: data }));
})()`);

let over;
const does = {
  move: ({ x, y }) => window.webContents.sendInputEvent({ type: 'mouseMove', x, y, modifiers: [...held, ...(pressed ? ['leftButtonDown'] : [])] }),
  down: ({ x, y, right, count = 1 }) => { pressed = !right; window.webContents.sendInputEvent({ type: 'mouseDown', x, y, button: right ? 'right' : 'left', clickCount: count, modifiers: held }); if (right) window.webContents.sendInputEvent({ type: 'contextMenu', x, y }); },
  up: ({ x, y, right, count = 1 }) => { pressed = false; window.webContents.sendInputEvent({ type: 'mouseUp', x, y, button: right ? 'right' : 'left', clickCount: count, modifiers: held }); },
  scroll: ({ x, y, by }) => window.webContents.sendInputEvent({ type: 'mouseWheel', x, y, deltaX: 0, deltaY: -by, hasPreciseScrollingDeltas: true, canScroll: true }),
  key: ({ key }) => {
    const parts = key.split('-');
    const last = parts.pop() || '-';
    const item = parts.length && accelerator(Menu.getApplicationMenu(), key);
    if (item?.click && !item.role) return window.webContents.send(...channel(item));
    press(last, parts.filter(Boolean));
  },
  type: ({ text }) => { for (const letter of text) press(letter === ' ' ? 'space' : letter); },
  hold: ({ keys }) => {
    const type = keys ? 'keyDown' : 'keyUp';
    held = keys ? [keys] : [];
    window.webContents.sendInputEvent({ type, keyCode: 'Meta', modifiers: held });
  },
  // Heard over and over for as long as it's there.
  over: async (step) => { clearInterval(over); over = setInterval(() => drag('dragover', step), 50); await drag('dragenter', step); },
  leave: () => { clearInterval(over); return drag('dragleave', {}); },
  drop: async (step) => {
    clearInterval(over);
    if (step.files) for (const type of ['dragEnter', 'dragOver', 'drop']) await dragFiles(type, step);
    else await drag('drop', step);
    carried?.();
    carried = null;
  },
  // The browser says a card is being dragged, once the mouse has moved far enough.
  carry: (step) => own('dragstart', step),
  own: ({ type, ...step }) => own(type, step),
  paste,
  choose: ({ x, y, n }) => window.webContents.executeJavaScript(`(() => {
    const select = document.elementFromPoint(${x}, ${y}).closest('select');
    Object.getOwnPropertyDescriptor(HTMLSelectElement.prototype, 'value').set.call(select, select.options[${n}].value);
    select.dispatchEvent(new Event('change', { bubbles: true }));
  })()`),
  // Its menu items need to be told which window they're for.
  zoom: ({ role, times = 1 }) => { for (let n = 0; n < times; n++) byRole(Menu.getApplicationMenu(), role).click({}, window, window.webContents); },
  wait: ({ ms }) => sleep(ms),
  shot: async ({ to }) => {
    const picture = await window.webContents.capturePage();
    fs.writeFileSync(to, picture.toPNG());
  },
  script: ({ code }) => window.webContents.executeJavaScript(code),
  // A menu item. If it asks for a file, it's answered with this one.
  menu: ({ item, path }) => {
    dialog.showSaveDialog = async () => ({ canceled: false, filePath: path });
    dialog.showOpenDialog = async () => ({ canceled: false, filePaths: [path] });
    // Its own click looks for a window in front, and this one never is.
    window.webContents.send({ E: 'menu:exportLibrary', I: 'menu:importLibrary', U: 'menu:updateModel', C: 'menu:checkUpdate' }[item[0]]);
  },
  // Shown as it is in the menu bar, which roles fill in for themselves.
  about: ({ to }) => {
    const tree = (menu) => menu.items.filter((item) => item.visible && !dropped.has(item.role?.toLowerCase())).map((item) => (item.type === 'separator' ? '-' : item.submenu && item.role !== 'services' ? [item.label, ...tree(item.submenu)] : `${item.label} ${keys(item.accelerator ?? item.getDefaultRoleAccelerator?.())}`.trim()));
    fs.writeFileSync(to, JSON.stringify({ size: window.getSize(), least: window.getMinimumSize(), title: window.getTitle(), menus: tree(Menu.getApplicationMenu()) }, null, 1));
  },
  // What has the keyboard, from Tab to Tab.
  tabs: async ({ times, back, to }) => {
    const places = [];
    for (let n = 0; n < times; n++) {
      press('tab', back ? ['shift'] : []);
      await sleep(40);
      places.push(await window.webContents.executeJavaScript(`(() => { const e = document.activeElement; const r = e.getBoundingClientRect(); return [r.x, r.y, r.width, r.height, [e.tagName, (e.title || e.getAttribute('aria-label') || e.textContent || e.placeholder || e.type || '').slice(0, 40), getComputedStyle(e).outline].join(' | ')]; })()`));
    }
    require('node:fs').writeFileSync(to, JSON.stringify(places));
  },
  close: () => window.close(),
  // Its icon in the Dock is clicked.
  reopen: async () => {
    app.emit('activate', {}, false);
    window = undefined;
    await ready();
  },
  tell: ({ channel, value }) => window.webContents.send(channel, value),
};

const dropped = new Set(['reload', 'forcereload', 'toggledevtools']);
/** `⌥⇧⌘V`, however it was written. */
function keys(accelerator = '') {
  const parts = accelerator.replace(/\+$/, 'plus').split('+').map((p) => p.toLowerCase());
  const has = (...names) => names.some((n) => parts.slice(0, -1).includes(n));
  const last = parts.at(-1).replace('plus', '+').toUpperCase();
  return `${has('control', 'ctrl') ? '⌃' : ''}${has('alt', 'option') ? '⌥' : ''}${has('shift') ? '⇧' : ''}${has('cmd', 'command', 'cmdorctrl', 'commandorcontrol') ? '⌘' : ''}${last}`;
}

/** A menu item's own `click` finds no window, as this one is never in front. */
function channel(item) {
  let sent;
  const real = BrowserWindow.getFocusedWindow;
  BrowserWindow.getFocusedWindow = () => ({ webContents: { send: (...what) => { sent = what; } } });
  try { item.click(); } finally { BrowserWindow.getFocusedWindow = real; }
  return sent;
}

const byRole = (menu, role) => menu.items.flatMap((item) => (item.role === role ? [item] : item.submenu ? [byRole(item.submenu, role)] : [])).find(Boolean);

/** Waits for the window, and for it to be ready to be used. */
async function ready() {
  while (!(window = BrowserWindow.getAllWindows()[0])) await sleep(20);
  if (window.webContents.isLoading()) await new Promise((go) => window.webContents.once('did-finish-load', go));
  await sleep(1200);
  // Fields show they have the keyboard, though the window can't have it.
  window.webContents.debugger.attach();
  await window.webContents.debugger.sendCommand('Emulation.setFocusEmulationEnabled', { enabled: true });
  // There's no AI here, which it says first of all.
  if (process.env.MUSE_KEEP_SETUP !== '1') {
    await window.webContents.executeJavaScript(`[...document.querySelectorAll('button')].find((b) => /Continue without AI|Skip for now/.test(b.textContent))?.click()`);
    await sleep(300);
  }
}

app.whenReady().then(async () => {
  await ready();
  reply({ ready: window.getContentSize() });
  for await (const line of readline.createInterface({ input: process.stdin })) {
    const step = JSON.parse(line);
    if (step.do === 'quit') break;
    try {
      const value = await does[step.do](step);
      await sleep(30);
      reply({ ok: true, value });
    } catch (e) {
      reply({ error: String(e) });
    }
  }
  window.webContents.session.flushStorageData();
  await sleep(300);
  app.exit(0);
});
