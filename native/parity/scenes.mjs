// What `window.mjs` does to both windows, and when it takes a picture. Places are in points.

export const click = (x, y, more = {}) => [{ do: 'move', x, y }, { do: 'down', x, y, ...more }, { do: 'up', x, y, ...more }];
export const right = (x, y) => click(x, y, { right: true });
export const wait = (ms) => ({ do: 'wait', ms });
export const shot = (name) => ({ shot: name });
export const key = (key) => ({ do: 'key', key });
/** Tab, so many times, and where each led. */
export const tabs = (name, times, back) => ({ tabs: name, times, back });
/** A picture after each of these many Tabs. */
const rings = (name, at, covered) => at.flatMap((n, i) => [{ ...tabs(`${name}-tabs`, n - (at[i - 1] ?? 0)), covered }, wait(250), shot(`${name}-${n}`)]);
export const text = (text) => ({ do: 'type', text });
/** What a card does under the mouse in ours. */
const moves = (name, x, y, as, once) => ({ moves: name, at: [x, y], as, once });
const over = (x, y) => ({ do: 'over', x, y });
const drop = (x, y, what = {}) => ({ do: 'drop', x, y, ...what });
const holding = (...steps) => [{ do: 'hold', keys: 'cmd' }, wait(100), ...steps, { do: 'hold', keys: '' }, wait(100)];
/** Boards are dragged by the page in 1.6.0 and by the mouse here. */
const reorder = (x, from, tos) => [
  { old: { do: 'own', type: 'dragstart', x, y: from }, new: { do: 'down', x, y: from } }, wait(50),
  ...tos.flatMap((y) => [{ old: { do: 'own', type: 'dragover', x, y }, new: { do: 'move', x, y } }, wait(300)]),
];
const letGo = (x, y) => ({ old: { do: 'own', type: 'dragend', x, y }, new: { do: 'up', x, y } });
const tell = (channel, value) => ({ do: 'tell', channel, value });
const syncing = (peer) => ({
  enabled: true, name: 'Desk Mac', deviceId: 'me', paired: true, listening: true, error: null, nearby: [], outgoingPair: null, incomingPair: null,
  peers: [{ deviceId: 'a', name: 'Studio Mac', online: true, status: 'idle', progress: null, sending: false, lastSyncedAt: 1767225600000, error: null, ...peer }],
});
const peer = (id, what) => ({ ...syncing({}).peers[0], deviceId: id, name: `Mac ${id}`, ...what });
/** In the list down the side of Settings. */
const section = (n) => [310, 185 + 34 * n];
/** 1.6.0's volume and full-screen buttons leave room for a ⋮ this doesn't have. */
const beside = (x, y) => click(x, y).map((step) => ({ old: step, new: { ...step, x: x + 48 } }));
/** Nothing there to be hovered. */
const away = [{ do: 'move', x: 700, y: 20 }, wait(300)];
const overVideo = [{ do: 'move', x: 600, y: 300 }, wait(400)];
const start = [wait(1500), ...away];
const [settings, board, more, plus] = [[186, 24], [100, 213], [213, 213], [210, 183]];
const release = `## ⚠️ Install this one by hand

Your Mac needs to be told about the new certificate, just this once. After that they install themselves.

## What's new

**Syncing between Macs.** Your library, on every Mac you have.

- **Pairing with a code** (six digits), which both show
- **Settings** has a window of its own
- **Shortcuts** for the keyboard, with \`+\` and \`-\`
- **Faster scrolling** in a library of many thousands of pictures, without anything to wait for
- **Better captions** for videos

Install: open the .pkg and follow along.`;

const zoomed = (role, key, times) => Array.from({ length: times }, () => ({ old: { do: 'zoom', role }, new: { do: 'key', key } }));

export const scenes = [
  // Left with another width, other sizes, Boards closed and zoomed in, as 1.6.0 itself saves them.
  { name: 'carried', before: [
    ...start, { do: 'move', x: 237, y: 600 }, { do: 'down', x: 237, y: 600 }, { do: 'move', x: 270, y: 600 }, { do: 'move', x: 310, y: 600 }, { do: 'up', x: 310, y: 600 },
    ...click(60, 183), ...click(1080, 24), { do: 'zoom', role: 'zoomin', times: 2 }, wait(800),
  ], steps: [
    ...start, shot('carried'), ...zoomed('zoomout', 'cmd--', 5), wait(800), ...away, shot('smaller'), ...zoomed('resetzoom', 'cmd-0', 1), wait(800), ...away, shot('usual'),
    ...zoomed('zoomin', 'cmd-=', 3), wait(500), { do: 'move', x: 400, y: 24 }, wait(300), ...click(300, 24), wait(700), ...away, shot('larger'),
  ] },
  // A folder with nothing in it yet.
  { name: 'fresh', empty: true, steps: [...start, shot('fresh')] },
  // The window and menus, then closed and opened again from the Dock.
  { name: 'about', steps: [...start, { about: 'about' }, ...click(...board), wait(400), { do: 'close' }, wait(300), { do: 'reopen' }, wait(1000), ...away, shot('reopened')] },
  // What Muse does by itself in its first quarter of a minute: palettes, the search index, old captions, the Trash.
  { name: 'launch', ai: true, age: [
    ['preferences:set', { emptyTrashAfterDays: 30 }],
    ['test:sql', `UPDATE images SET captions_version = 1 WHERE rowid < 9; DELETE FROM image_colors WHERE image_id IN (SELECT id FROM images WHERE rowid % 3 = 0); INSERT INTO sync_received (image_id) SELECT id FROM images WHERE rowid = 2;
      UPDATE images SET trashed_at = datetime('now', '-' || (rowid % 3 * 20 + 5) || ' days') WHERE is_trashed; DELETE FROM settings WHERE key = 'embedding_index_version'`],
  ], steps: [wait(21000), ...away, shot('launched')] },
  { name: 'older', age: 'older', steps: [...start, shot('older')] },
  { name: 'mixed', steps: [...start, ...click(100, 277), wait(300), drop(700, 400, { files: ['$DROPS'] }), wait(9000), ...away, shot('mixed'), wait(5500), ...click(70, 72), wait(700), ...away, shot('mixed-all')] },
  { name: 'capturing', captures: true, age: [['preferences:set', { acceptCaptures: true, captureFolderId: '$BOARD' }]], steps: [
    ...start, { capture: { file: '$MADE/drawing.svg', type: 'image/svg+xml' } }, { capture: { file: '$MADE/odd.avif', type: 'image/avif' } }, wait(500), ...away, shot('captured'),
    { capture: { file: '$MADE/film.mp4', type: 'video/mp4' } }, { capture: { file: '$MADE/film.mp4', type: 'video/mp4', as: 'again.mp4' } }, { capture: { file: '$MADE/words.txt', type: 'text/plain' } }, wait(500), ...away, shot('captured-more'),
  ] },
  { name: 'resizing', steps: [
    ...start, { do: 'move', x: 237, y: 600 }, wait(300), shot('edge'), { do: 'down', x: 237, y: 600 }, { do: 'move', x: 300, y: 600 }, { do: 'move', x: 700, y: 600 }, { do: 'up', x: 700, y: 600 }, ...away, shot('widest'),
    { do: 'move', x: 477, y: 600 }, { do: 'down', x: 477, y: 600 }, { do: 'move', x: 300, y: 600 }, { do: 'move', x: 20, y: 600 }, { do: 'up', x: 20, y: 600 }, ...away, shot('narrowest'),
  ] },
  { name: 'filing', ai: true, steps: [
    ...start, ...holding(...click(680, 150), ...click(900, 150)), ...right(900, 150), ...click(960, 232), wait(300), ...away, shot('filing'), ...click(960, 262), wait(600), ...click(700, 20), ...away, shot('filed'),
    ...right(680, 150), ...click(740, 224), wait(2500), ...away, shot('again'),
    ...click(90, 141), wait(500), ...right(350, 150), wait(200), ...click(410, 200), wait(600), ...away, shot('deleted'),
  ] },
  { name: 'tabbing', ai: true, steps: [...start, tabs('tab-main', 30), shot('tabbing'), tabs('tab-back', 8, true), ...click(680, 150), wait(1000), { ...tabs('tab-open', 45), covered: [38, 39, 40] }, shot('tabbing-open'), key('escape'), wait(500), ...click(...settings), wait(500), tabs('tab-settings', 40), shot('tabbing-settings')] },
  // The ring, on one of everything.
  { name: 'rings', ai: true, steps: [...start, ...rings('ring', [1, 2, 3, 6, 7, 9, 16, 17, 18, 19]), ...click(680, 150), wait(1000), ...rings('ring-open', [1, 2, 3, 4, 5, 6, 13, 20, 21, 23])] },
  // Tab goes on from what was clicked last, so each starts with a click in it.
  { name: 'tabbing-board', ai: true, steps: [...start, ...click(...plus), wait(400), tabs('tab-board-empty', 5), key('escape'), wait(300), ...click(...plus), wait(400), text('neon'), tabs('tab-board', 7), shot('tab-board'), ...click(820, 256), wait(400), tabs('tab-board-name', 6), shot('tab-board-name')] },
  { name: 'tabbing-sections', ai: true, steps: [
    ...start, { world: { models: ['qwen3-vl:8b-instruct', 'nomic-embed-text:latest'] } }, ...click(...settings), wait(300),
    ...[0, 2, 3, 4, 5].flatMap((n) => [...click(...section(n)), wait(800), tabs(`tab-section-${n}`, 12), shot(`tab-section-${n}`)]),
    ...click(...section(1)), wait(500), tell('sync:state', { ...syncing({}), nearby: [{ deviceId: 'n', name: 'Kitchen Mac' }] }), wait(400), tabs('tab-section-1', 12), shot('tab-section-1'),
  ] },
  { name: 'tabbing-menus', steps: [
    ...start, ...right(730, 150), wait(300), tabs('tab-menu', 5), shot('tab-menu'), key('escape'), ...click(700, 20), wait(300),
    ...right(...board), wait(300), tabs('tab-board-menu', 4), shot('tab-board-menu'), ...click(700, 20), wait(300),
    { world: { release: { tag_name: 'v9.1.0', body: release }, packageEnds: null } }, { do: 'menu', item: 'Check for Updates…' }, wait(900), ...click(700, 330), tabs('tab-update', 5), shot('tab-update'), ...click(700, 625), wait(400),
    ...['confirm', 'failed'].flatMap((phase) => [tell('sync:state', { ...syncing({}), outgoingPair: { deviceId: 'n', name: 'Kitchen Mac', phase, code: '482913', error: null } }), wait(300), ...click(700, 420), tabs(`tab-pair-${phase}`, 3), shot(`tab-pair-${phase}`)]),
    tell('sync:state', syncing({})), wait(300),
  ] },
  // On from whichever part of the dialog was clicked.
  { name: 'tabbing-duplicate', steps: [
    ...start, { do: 'menu', item: 'Export Library…', path: '$MADE/both.muse' }, wait(1500), { do: 'menu', item: 'Import Library…', path: '$MADE/both.muse' }, wait(4500), shot('duplicate'),
    ...[['title', 410, 176], ['between', 700, 330], ['picture', 550, 400], ['foot', 450, 690]].flatMap(([name, x, y]) => [...click(x, y), wait(200), tabs(`tab-duplicate-${name}`, 5), shot(`tab-duplicate-${name}`)]),
  ] },
  { name: 'tabbing-video', steps: [...start, ...click(400, 150), ...away, wait(1000), ...rings('ring-video', [1, 2]), ...rings('ring-video-in', [1, 2, 3, 4], [0]),
    // Ours has no ⋮.
    { old: { do: 'tabs', times: 1, to: '/dev/null' }, new: {} }, ...rings('ring-video-line', [1], [0]), ...rings('ring-video-after', [1, 2])] },
  // Whatever was last clicked has the keyboard. The mouse reaches the whole square round each button.
  { name: 'video-clicked', steps: [...start, ...click(400, 150), ...away, wait(1000), ...overVideo, ...click(280, 577), ...away, wait(700), shot('clicked-play'), key('shift'), wait(300), shot('clicked-play-key'),
    { do: 'move', x: 302, y: 599 }, wait(400), shot('clicked-corner'), { do: 'move', x: 302, y: 606 }, wait(400), shot('clicked-below'),
    ...beside(977, 577), ...away, wait(900), shot('clicked-mute'), key('shift'), wait(300), shot('clicked-mute-key'),
    { old: { do: 'move', x: 977, y: 577 }, new: { do: 'move', x: 1025, y: 577 } }, wait(400), ...beside(925, 577), ...away, wait(900), shot('clicked-volume'), key('shift'), wait(300), shot('clicked-volume-key'), key('right'), wait(300), shot('clicked-volume-right')] },
  { name: 'video-line', steps: [...start, ...click(400, 150), ...away, wait(1000), ...overVideo, ...click(600, 300), wait(1000), ...click(500, 603), ...away, wait(900), shot('line'), key('shift'), wait(300), shot('line-key'), key('right'), wait(500), shot('line-right'),
    ...click(600, 620), wait(700), shot('line-low'), key('space'), wait(300), shot('line-space'), ...click(600, 300), wait(300), ...away, key('shift'), wait(500), shot('line-video')] },
  // The controls stay for Tab, whatever the mouse does, and not for anything clicked.
  { name: 'video-staying', steps: [...start, ...click(400, 150), ...away, wait(1000), { ...tabs('staying', 2) }, ...overVideo, wait(3000), ...away, wait(500), shot('staying'), { ...tabs('staying-play', 1), covered: [0] }, key('space'), wait(600), shot('staying-pressed'), key('space'), wait(3000), shot('staying-again')] },
  { name: 'video-leaving', steps: [...start, ...click(400, 150), ...away, wait(1000), ...overVideo, ...beside(977, 577), wait(300), { do: 'move', x: 600, y: 300 }, wait(3200), shot('leaving'), key('shift'), wait(300), shot('leaving-key'), { do: 'move', x: 610, y: 300 }, wait(300), shot('leaving-over'), key('space'), wait(300), shot('leaving-space')] },
  // 1.6.0's own menu can't be reached from here, so there it's just told what was chosen.
  { name: 'choosing', ai: true, steps: [
    ...start, ...click(680, 150), wait(1000), tabs('choose-lens', 3), { do: 'choose', x: 380, y: 745, n: 0, key: 'space' }, wait(1000), shot('chosen-lens'), key('escape'), wait(500),
    ...click(...settings), wait(500), ...click(...section(2)), wait(800), tabs('choose-days', 10), shot('choose-days'),
    ...click(...section(4)), wait(800), tabs('choose-board', 4), { do: 'choose', x: 980, y: 440, n: 3, key: 'down' }, wait(400), shot('chosen-board'), { do: 'choose', x: 980, y: 440, n: 1, key: 'up' }, wait(400), shot('chosen-board-again'),
  ] },
  { name: 'pressing', steps: [
    ...start, tabs('press-untagged', 4), key('space'), wait(400), shot('pressed-untagged'), tabs('press-boards', 2), key('enter'), wait(500), shot('pressed-boards'), key('enter'), wait(500),
    tabs('press-trash', 1, true), key('enter'), wait(500), shot('pressed-trash'), ...click(100, 73), wait(400), key('='), wait(400), shot('pressed-after-click'),
    tabs('press-grid', 16), key('space'), wait(500), key('down'), wait(500), shot('pressed-grid'),
    ...click(...settings), wait(400), ...click(...section(0)), wait(400), tabs('press-switch', 7), shot('press-switch'), key('space'), wait(400), shot('pressed-switch'), key('escape'), wait(400), shot('pressed-escape'),
    ...click(...board), wait(400), ...click(680, 150), wait(1000), tabs('press-back', 1), key('space'), wait(900), shot('pressed-back'),
  ] },
  // Scrolled with the keys, before anything is clicked, after a click on the grid, and in the list of boards.
  { name: 'scrolling', steps: [
    ...start, key('down'), key('pagedown'), wait(600), shot('keys-first'), ...click(700, 262), key('down'), wait(500), ...away, shot('keys-down'), key('pagedown'), wait(700), shot('keys-page'), key('space'), wait(700), shot('keys-space'),
    key('up'), key('up'), wait(500), shot('keys-up'), key('end'), wait(900), shot('keys-end'), key('pageup'), wait(700), shot('keys-page-up'), key('home'), wait(900), shot('keys-home'),
    ...click(100, 72), wait(500), key('end'), wait(700), shot('keys-sidebar'),
  ] },
  { name: 'main', steps: [...start, shot('main'), { do: 'scroll', x: 700, y: 400, by: 700 }, wait(600), shot('scrolled'), { do: 'scroll', x: 700, y: 400, by: 9000 }, wait(600), shot('bottom')] },
  { name: 'sidebar', steps: [
    ...start, ...click(...more), wait(400), ...away, shot('nested'),
    ...click(...board), wait(600), ...away, shot('board'),
    ...click(90, 141), wait(600), ...away, shot('trash'),
    ...right(90, 141), wait(200), shot('trash-menu'), key('escape'), ...click(700, 20), wait(200),
    ...click(60, 183), wait(400), ...away, shot('boards-collapsed'),
    ...click(60, 183), wait(500), ...right(...board), wait(200), shot('board-menu'),
    ...click(140, 230), wait(300), shot('renaming'), text('Screens'), key('enter'), wait(500), ...away, shot('renamed'),
  ] },
  { name: 'empty', steps: [...start, ...click(100, 309), wait(600), ...away, shot('empty'), { do: 'move', x: 212, y: 24 }, wait(500), shot('help')] },
  { name: 'cards', steps: [
    ...start, { do: 'move', x: 400, y: 150 }, wait(300), shot('hovered'),
    { do: 'hold', keys: 'cmd' }, wait(200), shot('picking'),
    ...click(400, 150), ...click(730, 150), ...away, shot('picked'), { do: 'hold', keys: '' }, wait(200),
    ...right(730, 150), wait(300), shot('menu-many'),
    ...click(790, 192), wait(300), shot('menu-tags'), text('po'), wait(300), shot('menu-suggestions'),
    key('escape'), wait(200), shot('menu-escaped'), ...click(700, 20), wait(200),
    ...right(1000, 700), wait(300), shot('menu-low'),
  ] },
  // Only ours do. What the mouse does over one that's playing is the same as over one that isn't.
  { name: 'playing', steps: [
    ...start, { do: 'move', x: 383, y: 364 }, wait(900), moves('gif', 383, 364, 'picture'), key('cmd-,'), wait(500), moves('gif-covered', 383, 364, 'still'), key('escape'), wait(300), ...away, moves('gif-left', 383, 364, 'still'),
    { do: 'move', x: 650, y: 364 }, wait(900), moves('photo', 650, 364, 'still'),
    { do: 'move', x: 400, y: 150 }, wait(900), moves('video', 400, 150, 'video'), { do: 'hold', keys: 'cmd' }, wait(300), moves('video-picking', 400, 150, 'video'), { do: 'hold', keys: '' },
    { do: 'scroll', x: 400, y: 150, by: 40 }, wait(600), moves('video-scrolled', 400, 110, 'video'), shot('playing-scrolled'), { do: 'scroll', x: 400, y: 150, by: -40 }, wait(600),
    ...right(400, 150), wait(500), shot('playing-menu'), key('escape'), ...click(700, 20), wait(300),
    ...click(1200, 24), { do: 'move', x: 400, y: 150 }, wait(900), moves('video-typing', 400, 150, 'video'), ...click(400, 150), wait(1200), key('escape'), wait(700), ...away, moves('video-left', 400, 150, 'still'), shot('playing-closed'),
    { do: 'move', x: 400, y: 150 }, wait(900), { do: 'carry', x: 400, y: 150 }, over(100, 245), wait(300), drop(100, 245), wait(500), ...away, shot('playing-moved'),
  ] },
  // Opened while they play, they go on from there: at once, and with no other time shown.
  { name: 'playing-on', steps: [
    ...start, { do: 'move', x: 400, y: 150 }, wait(4000), ...click(400, 150), moves('video-growing', 400, 200, 'video', true), wait(700), { do: 'move', x: 600, y: 300 }, wait(400), shot('video-on'),
    ...away, key('escape'), wait(700), { do: 'move', x: 383, y: 364 }, wait(2500), shot('gif-before'), ...click(383, 364), shot('gif-growing'), wait(500), shot('gif-on'), ...away, moves('gif-goes-on', 600, 350, 'picture'), key('escape'), wait(700), ...away, shot('gif-closed'),
  ] },
  { name: 'sizes', steps: [...start, key('='), key('='), key('='), wait(500), shot('bigger'), ...Array(7).fill(key('-')), wait(700), shot('smallest'), ...click(1200, 24), text('water'), wait(200), shot('typed')] },
  { name: 'spelling', steps: [
    ...start, ...click(1200, 24), text('qwertish mountian and'), wait(300), text(' xylofon'), wait(900), shot('spelling-search'), text(' '), wait(900), shot('spelling-after'),
    ...click(700, 20), wait(600), shot('spelling-left'), ...click(1190, 24), wait(1500), shot('spelling-back'),
    ...click(700, 20), ...click(...plus), wait(400), text('A qwertish one, teh best'), wait(900), shot('spelling-prompt'), key('left'), key('left'), wait(900), shot('spelling-inside'),
    key('right'), key('right'), text(' thing and'), wait(900), ...Array(6).fill(key('backspace')), wait(900), shot('spelling-erased'),
    ...Array(6).fill(key('left')), wait(900), shot('spelling-away'), key('x'), wait(900), shot('spelling-changed'), key('right'), key('right'), key('right'), wait(900), shot('spelling-changed-away'),
  ] },
  { name: 'drops', steps: [...start, { do: 'over', x: 700, y: 400 }, wait(400), shot('over'), { do: 'leave' }, wait(400), shot('left')] },
  { name: 'moving', steps: [
    ...start, { do: 'carry', x: 400, y: 150 }, over(100, 245), wait(300), shot('carrying'), drop(100, 245), wait(500), ...away,
    ...holding(...click(680, 150), ...click(900, 150)), { do: 'carry', x: 900, y: 150 }, over(100, 277), wait(300), drop(100, 277), wait(500), ...away, shot('moved'),
    ...reorder(100, 309, [277, 250, 240]), shot('reordering'), letGo(100, 240), wait(500), ...away, shot('reordered'),
  ] },
  { name: 'tidying', steps: [
    // One tagged with a new tag, two with an old one, three trashed one way or another.
    ...start, ...right(730, 150), ...click(790, 160), wait(200), text('Brand new'), key('enter'), wait(500), key('escape'), ...click(700, 20), wait(300), ...away, shot('tagged'),
    ...holding(...click(680, 150), ...click(900, 150)), ...right(900, 150), ...click(960, 192), wait(200), text('POSTER'), key('enter'), wait(500), ...click(700, 20), ...away, shot('tagged-many'),
    ...right(430, 360), wait(200), shot('menu-one'), key('escape'), ...click(700, 20), wait(200),
    ...holding(...click(680, 150), ...click(900, 150)), ...right(900, 150), ...click(960, 295), wait(500), ...away, shot('trashed'),
    ...click(90, 141), wait(500), ...right(350, 150), wait(200), shot('menu-trashed'), ...click(410, 160), wait(500), ...away, shot('restored'),
    ...right(90, 141), wait(200), ...click(150, 193), wait(500), ...away, shot('emptied'),
  ] },
  { name: 'boards', steps: [...start, ...click(...board), wait(400), ...right(...board), wait(200), ...click(150, 265), wait(600), ...away, shot('board-deleted'),
    ...click(90, 141), wait(400), ...right(90, 141), wait(200), ...click(150, 161), wait(500), ...away, shot('all-restored')] },
  { name: 'importing', steps: [
    ...start, ...click(100, 277), wait(500),
    drop(700, 400, { files: ['$PICTURES'] }), wait(6000), ...away, shot('imported'), wait(5000), shot('banner-gone'),
    drop(700, 400, { addresses: ['$WEB/one.png'] }), wait(1000), { do: 'paste', text: '$WEB/two.png' }, wait(1000), { do: 'paste', text: 'only words' }, wait(500),
  ] },
  { name: 'finding', ai: true, steps: [...start, ...click(1200, 24), text('neon poster'), key('enter'), wait(1000), ...away, shot('found'), ...Array(11).fill(key('backspace')), wait(500), shot('cleared')] },
  // Pictures the AI hasn't got to yet, some of which it can't make sense of, and words it can't.
  { name: 'unindexed', ai: true, age: [['ai:upgrade'], ['test:sql', `UPDATE images SET notes = 'unembeddable' WHERE id IN (SELECT id FROM images WHERE is_trashed = 0 AND file_type != 'mp4' ORDER BY hash DESC LIMIT 6) AND rowid % 2;
    DELETE FROM image_embeddings WHERE image_id IN (SELECT id FROM images WHERE is_trashed = 0 AND file_type != 'mp4' ORDER BY hash DESC LIMIT 6)`]], steps: [
    ...start, ...click(1200, 24), text('unembeddable'), key('enter'), wait(1000), ...away, shot('not-understood'), ...Array(12).fill(key('backspace')), wait(500),
    ...click(680, 150), wait(1500), ...away, shot('not-indexed-1'), ...[2, 3, 4, 5].flatMap((n) => [key('right'), wait(1500), ...away, shot(`not-indexed-${n}`)]),
  ] },
  { name: 'none-indexed', ai: true, age: [['ai:upgrade'], ['test:sql', 'DELETE FROM image_embeddings']], steps: [
    ...start, ...click(1200, 24), text('neon poster'), key('enter'), wait(1000), ...away, shot('nothing-indexed'), ...Array(11).fill(key('backspace')), wait(500),
    ...click(...plus), wait(400), text('neon night posters'), ...click(860, 642), wait(2500), shot('board-of-nothing'), key('escape'), wait(300),
    ...click(680, 150), wait(1500), ...away, shot('only-one-indexed'), key('right'), wait(1500), ...away, shot('two-indexed'),
  ] },
  // What it says while it looks at pictures one by one, slowly enough to be seen.
  { name: 'accurate', ai: true, alone: true, age: [['test:sql', "UPDATE images SET alt_text = 'Neon night posters', notes = 'Neon posters at night, ' || notes WHERE id IN (SELECT id FROM images WHERE is_trashed = 0 ORDER BY hash LIMIT 30)"], ['ai:upgrade']], steps: [
    ...start, ...click(...plus), wait(400), text('neon night posters'), ...click(500, 482), wait(200), ...away, shot('accurate-form'), { world: { thinking: 1600 } }, ...click(860, 642),
    wait(700), shot('accurate-analyzing'), wait(1400), shot('accurate-searching'), wait(1800), shot('accurate-checking'), wait(3000), shot('accurate-checking-on'),
    { world: { thinking: 0 } }, wait(4000), shot('accurate-done'), ...click(892, 491), wait(700), ...away, shot('accurate-opened'),
  ] },
  // The strip as it was left, in another picture and after the window's been closed. 1.6.0 can only be
  // told how many to suggest in Settings.
  { name: 'strip-kept', ai: true, age: [['ai:upgrade']], steps: [
    ...start, ...click(680, 150), wait(1200), { do: 'choose', x: 380, y: 745, n: 2 }, wait(800), ...click(1075, 745), wait(800), key('right'), wait(1200), ...away, shot('kept-next'),
    ...click(458, 746), wait(400), ...click(700, 600), wait(300), { do: 'choose', x: 380, y: 745, n: 3 }, wait(800), ...away, shot('kept-wide'),
    { old: { do: 'script', code: 'window.electronAPI.setSimilarityPrefs({ maxResults: 4 }).then(() => 0)' }, new: {} },
    ...[click(458, 746), wait(400), click(274, 418), wait(200), click(517, 658), wait(800)].flat().map((step) => ({ old: {}, new: step })),
    key('escape'), wait(500), { do: 'close' }, wait(300), { do: 'reopen' }, wait(1200), ...click(680, 150), wait(1500), ...away, shot('kept-few'),
  ] },
  { name: 'toasts', steps: [
    ...start, tell('autotag:progress', { current: 2, total: 9, status: 'Tagging' }), wait(700), shot('ai-toast'),
    tell('sync:summary', { deviceId: 'a', name: 'Studio Mac', added: 12, removed: 1, changed: 3 }), wait(500), shot('both-toasts'), wait(5500), shot('ai-only'),
    tell('embedding:progress', { current: 9, total: 9, status: 'Done' }), wait(1000), shot('ai-done'), wait(3000), shot('no-toasts'),
  ] },
  { name: 'syncing', steps: [
    ...start, tell('sync:state', syncing({ status: 'syncing', progress: { done: 3, total: 20 } })), wait(600), shot('receiving'),
    { do: 'move', x: 159, y: 24 }, wait(500), shot('receiving-card'), ...away,
    tell('sync:state', syncing({ status: 'error', error: 'Couldn’t reach Studio Mac' })), wait(600), shot('sync-failing'), { do: 'move', x: 159, y: 24 }, wait(500), shot('sync-failing-card'), ...away,
    tell('sync:state', syncing({})), wait(2500), shot('synced'),
  ] },
  { name: 'sync-icon', steps: [
    ...start, tell('sync:state', syncing({ status: 'syncing', progress: { done: 3, total: 20 } })), wait(600), tell('sync:state', syncing({})), wait(700), shot('sync-lingering'), wait(1800), shot('sync-gone'),
    tell('sync:state', syncing({ status: 'error', error: 'Couldn’t reach Studio Mac' })), wait(600), ...click(159, 24), wait(700),
    // 1.6.0 looks again at what's really so.
    tell('sync:state', syncing({ status: 'error', error: 'Couldn’t reach Studio Mac' })), wait(400), ...away, shot('sync-clicked'),
  ] },
  { name: 'folding', steps: [
    ...start, ...click(60, 183), wait(500), shot('folded-boards'), { do: 'close' }, wait(300), { do: 'reopen' }, wait(1200), ...away, shot('folded-still'), ...click(60, 183), wait(800), ...away, shot('unfolded'),
  ] },
  { name: 'trashing', steps: [
    ...start, ...click(680, 150), wait(1000), ...click(1245, 350), wait(900), ...away, shot('trashed'), key('escape'), wait(700), ...click(90, 141), wait(600), ...away, shot('in-trash'),
    ...click(350, 150), wait(1000), ...away, shot('trash-open'), ...click(1245, 350), wait(900), ...away, shot('trash-restored'),
    ...click(90, 72), wait(600), ...click(680, 150), wait(1000), ...click(1245, 350), wait(900), ...click(90, 141), wait(600), ...click(350, 150), wait(1000), ...click(1245, 388), wait(900), ...away, shot('deleted-for-good'),
  ] },
  // Eight at most are suggested.
  { name: 'many-tags', age: [...Array.from({ length: 11 }, (_, n) => ['tags:create', `sign ${n + 10}`]), ['test:sql', "INSERT INTO image_tags (image_id, tag_id) SELECT (SELECT id FROM images WHERE is_trashed = 0 ORDER BY hash LIMIT 1 OFFSET 20), id FROM tags WHERE name LIKE 'sign%'"]], steps: [
    ...start, ...click(680, 150), wait(1000), ...click(1376, 180), wait(300), text('sign'), wait(400), ...away, shot('eight-tags'), text(' 1'), wait(400), shot('fewer-tags'), key('escape'), key('escape'), wait(700),
    ...right(730, 150), wait(300), ...click(790, 171), wait(300), text('sign'), wait(300), ...away, shot('menu-many-tags'),
  ] },
  { name: 'focus', ai: true, steps: [
    ...start, ...click(680, 150), wait(1500), ...away, shot('focus'),
    { do: 'scroll', x: 600, y: 300, by: -200 }, wait(400), shot('zoomed'), { do: 'down', x: 600, y: 300 }, { do: 'move', x: 700, y: 340 }, { do: 'up', x: 700, y: 340 }, ...away, shot('panned'),
    key('right'), wait(1000), shot('next'), key('left'), wait(800), key('cmd-c'), wait(600), shot('copied'), wait(2200),
    ...click(500, 810), wait(1000), ...away, shot('followed'), ...click(300, 810), wait(1000), ...away, shot('followed-back'),
    key('escape'), wait(600), shot('closed'),
  ] },
  { name: 'strip', ai: true, steps: [
    ...start, ...click(680, 150), wait(1200), ...click(1075, 745), wait(1000), ...away, shot('by-color'), ...click(1075, 745), wait(1000),
    { do: 'choose', x: 380, y: 745, n: 0 }, wait(1000), ...away, shot('strict'), { do: 'choose', x: 380, y: 745, n: 2 }, wait(1000), ...away, shot('narrow'),
    ...click(458, 746), wait(400), ...away, shot('suggestions'), ...click(700, 600), wait(300), ...away, shot('suggestions-gone'),
  ] },
  { name: 'video', steps: [
    ...start, ...click(400, 150), ...away, wait(700), shot('video-start'), wait(3000), shot('video-idle'),
    { do: 'move', x: 600, y: 300 }, wait(600), shot('video'), ...away, shot('video-left'), wait(400),
    ...click(600, 300), wait(500), shot('video-paused'), { do: 'move', x: 600, y: 604 }, wait(500), shot('video-timeline'),
    ...click(800, 604), wait(700), shot('video-sought'), { do: 'move', x: 280, y: 578 }, wait(400), shot('video-play'),
    ...beside(977, 578), wait(700), shot('video-sound'), ...beside(925, 578), wait(500), shot('video-quieter'), ...beside(910, 578), wait(500), shot('video-quiet'),
    ...click(600, 300), wait(1000), key('space'), wait(500), key('up'), key('up'), wait(100), shot('video-space'), { old: { do: 'move', x: 977, y: 578 }, new: { do: 'move', x: 1025, y: 578 } }, wait(400), shot('video-up'),
    { do: 'down', x: 700, y: 604 }, { do: 'move', x: 500, y: 500 }, wait(400), shot('video-scrubbing'), { do: 'up', x: 500, y: 500 }, wait(300), shot('video-scrubbed'),
    key('right'), wait(800), shot('video-nudged'), ...click(600, 300), wait(300), key('escape'), wait(700), shot('video-closed'),
  ] },
  { name: 'drawing', steps: [...start, drop(700, 400, { files: ['$MADE/drawing.svg'] }), wait(1500), ...away, shot('drawing'), ...click(320, 150), wait(1200), ...away, shot('drawing-open')] },
  // libvips can't read these, but a browser can.
  { name: 'bitmap', steps: [...start, drop(700, 400, { files: ['$MADE/flat.bmp'] }), wait(1500), ...away, shot('bitmap'), ...click(320, 150), wait(1200), key('cmd-c'), wait(600), ...away, shot('bitmap-open')] },
  { name: 'bundles', steps: [
    ...start, { old: { do: 'menu', item: 'Export Library…', path: '$MADE/old.muse' }, new: { do: 'menu', item: 'Export Library…', path: '$MADE/new.muse' } }, wait(1500), shot('exported'), wait(3500), shot('export-gone'),
    { do: 'menu', item: 'Import Library…', path: '$MADE/drawing.svg' }, wait(700), shot('import-failed'), key('escape'), wait(300),
    { old: { do: 'menu', item: 'Import Library…', path: '$MADE/old.muse' }, new: { do: 'menu', item: 'Import Library…', path: '$MADE/old.muse' } }, wait(2000), shot('duplicate'),
    ...click(900, 700), wait(300), shot('import-cancelled'), { do: 'menu', item: 'Import Library…', path: '$MADE/old.muse' }, wait(2000),
    ...click(920, 677), wait(700), ...click(450, 632), wait(300), shot('duplicate-rest'), ...click(810, 677), wait(2500), shot('import-done'),
  ] },
  { name: 'setup-failed', setup: true, steps: [wait(1500), shot('engine-down'), ...click(700, 480), wait(700), shot('engine-down-again'), { old: { do: 'move', x: 700, y: 567 }, new: { do: 'move', x: 700, y: 559 } }, wait(300), ...click(700, 563), ...away, shot('without-ai')] },
  { name: 'setup', ai: true, setup: true, steps: [
    wait(1500), shot('needs-models'), { world: { pull: null } }, ...click(700, 465), wait(900), shot('getting-models'), { world: { pull: 'done' } }, wait(500), shot('models-ready'), wait(1700), ...away, shot('set-up'),
  ] },
  { name: 'model', ai: true, steps: [
    ...start, { world: { pull: 'refused', models: [] } }, { do: 'menu', item: 'Update AI Model…' }, wait(900), shot('model-failed'),
    { world: { pull: null } }, ...click(700, 505), wait(700), shot('model-downloading'), { world: { pull: 'done' } }, wait(700), ...away, shot('model-confirm'), key('escape'), wait(200), ...click(700, 570), wait(400), ...away, shot('model-closed'),
    { world: { models: ['qwen3-vl:8b-instruct', 'nomic-embed-text:latest'] } }, { do: 'menu', item: 'Update AI Model…' }, wait(700), ...click(700, 523), wait(500), shot('model-started'), wait(12000), ...away, shot('model-finished'),
  ] },
  { name: 'updates', steps: [
    ...start, { world: { release: null } }, { do: 'menu', item: 'Check for Updates…' }, wait(500), shot('checking'), { world: { release: { tag_name: 'v1.0' } } }, wait(700), shot('up-to-date'), ...click(700, 490), wait(300),
    { world: { release: 500 } }, { do: 'menu', item: 'Check for Updates…' }, wait(700), shot('check-failed'),
    { world: { release: { tag_name: 'v9.1.0', body: release }, packageEnds: null } }, ...click(700, 500), wait(700), ...away, shot('update'),
    ...click(560, 535), wait(500), ...away, shot('update-notes'), { do: 'scroll', x: 700, y: 500, by: 120 }, wait(300), shot('update-notes-end'), ...click(560, 435), wait(500),
    ...click(700, 583), wait(900), ...away, shot('update-downloading'), { world: { packageEnds: 'cut' } }, wait(500), shot('update-cut'),
    { world: { packageEnds: 'whole' } }, ...click(700, 505), wait(1200), shot('installing'), wait(1800), ...away, shot('install-failed'),
    { do: 'tell', channel: 'update:available', value: { version: '9.2', currentVersion: '1.6.0', notes: '', pkgUrl: 'x', size: 0, filename: 'x.pkg' } }, wait(300), ...click(700, 530), wait(300),
    { do: 'tell', channel: 'update:available', value: { version: '9.2', currentVersion: '1.6.0', notes: '', pkgUrl: 'x', size: 0, filename: 'x.pkg' } }, wait(300), ...away, shot('update-bare'),
  ] },
  { name: 'new-board', ai: true, steps: [
    ...start, ...click(...plus), wait(400), ...away, shot('board-form'), text('neon night posters'), wait(300), shot('board-typed'), { do: 'move', x: 480, y: 590 }, wait(300), shot('board-number'),
    ...click(480, 590), key('up'), key('up'), key('down'), wait(200), ...away, shot('board-counted'),
    ...click(820, 256), wait(400), ...away, shot('board-empty'), text('Quite new'), key('enter'), wait(700), shot('board-made'), key('escape'), wait(300), ...away, shot('board-in-list'),
    ...click(...plus), wait(300), text('neon night posters'), ...click(860, 642), wait(2500), shot('board-found'), ...click(892, 491), wait(700), ...away, shot('board-opened'),
  ] },
  { name: 'no-board', steps: [
    ...start, ...click(...plus), wait(300), text('neon night posters'), ...click(445, 484), ...click(445, 484), ...click(445, 484), wait(100), ...click(860, 642), wait(900), shot('board-none'), ...click(892, 476), wait(300), ...away, shot('board-again'),
    ...click(1300, 700), wait(300), ...away, shot('board-left'),
  ] },
  { name: 'no-ai', steps: [...start, ...click(680, 150), wait(1000), ...away, shot('no-ai')] },
  { name: 'details', steps: [
    ...start, ...click(680, 150), wait(1000), ...click(1200, 105), wait(300), ...away, shot('titling'), text(' more'), key('enter'), wait(500), shot('titled'),
    ...click(1379, 137), wait(300), text(' and words'), ...away, shot('describing'), key('enter'), wait(500), ...away, shot('described'),
  ] },
  { name: 'more-details', steps: [
    ...start, ...click(680, 150), wait(1000), ...click(1376, 180), wait(300), ...away, shot('tagging'), text('pos'), wait(300), shot('tag-suggested'), key('enter'), wait(500), ...away, shot('tag-added'),
    { do: 'move', x: 1150, y: 205 }, wait(300), shot('tag-hovered'),
    ...click(980, 24), wait(500), ...away, shot('slid'), ...click(1041, 24), wait(500), ...away, shot('nearer'), { do: 'down', x: 980, y: 24 }, { do: 'move', x: 1020, y: 40 }, { do: 'move', x: 1200, y: 40 }, { do: 'up', x: 1200, y: 40 }, wait(400), ...away, shot('nearest'),
    key('left'), key('left'), wait(400), ...away, shot('slid-by-key'), key('='), wait(300), key('escape'), wait(700), ...away, shot('slid-closed'),
    ...click(1000, 24), wait(500), key('right'), key('up'), key('='), wait(500), ...away, shot('sized-by-key'), ...click(700, 860), key('='), wait(500), ...away, shot('sized-after'),
  ] },
  { name: 'settings', ai: true, steps: [
    ...start, ...click(...settings), wait(500), ...away, shot('settings-general'), ...click(1071, 327), wait(300), ...away, shot('settings-checking'),
    { world: { release: 500 } }, ...click(1023, 230), wait(700), shot('settings-checked'), ...click(882, 368), wait(300), ...click(...section(1)), wait(300), ...click(...section(0)), wait(400), ...away, shot('settings-check-failed'),
    { do: 'move', x: 310, y: 253 }, wait(300), shot('settings-hovered'),
    ...click(...section(2)), wait(700), ...away, shot('settings-library'), { do: 'choose', x: 983, y: 554, n: 2 }, wait(200), ...click(1071, 554), wait(400), ...away, shot('settings-emptying'), { do: 'choose', x: 983, y: 554, n: 0 }, wait(300), ...away, shot('settings-emptying-sooner'),
    ...click(...section(4)), wait(800), ...away, shot('settings-extension'), { do: 'choose', x: 980, y: 440, n: 3 }, wait(300), ...click(1071, 372), wait(700), ...away, shot('settings-captures'),
    ...click(...section(5)), wait(400), ...away, shot('settings-shortcuts'), ...click(1115, 139), wait(300), ...away, shot('settings-closed'),
    key('cmd-,'), wait(300), ...away, shot('settings-again'), ...click(100, 500), wait(300), ...away, shot('settings-left'),
  ] },
  { name: 'settings-ai', ai: true, steps: [
    ...start, { world: { models: ['qwen3-vl:8b-instruct', 'nomic-embed-text:latest'] } }, ...click(...settings), wait(300), ...click(...section(3)), wait(800), ...away, shot('settings-ai'),
    ...click(1055, 668), wait(300), ...away, shot('settings-strict'), { do: 'down', x: 950, y: 733 }, { do: 'move', x: 1010, y: 740 }, wait(200), shot('settings-most'), { do: 'up', x: 1010, y: 740 }, wait(500), ...away, shot('settings-fewer'),
    { do: 'scroll', x: 750, y: 500, by: 500 }, wait(300), shot('settings-ai-end'), { do: 'scroll', x: 750, y: 500, by: -500 }, wait(300), ...click(1070, 545), ...click(1018, 450), wait(300), ...away, shot('settings-sure'), ...click(1040, 450), wait(300), shot('settings-started'), wait(12000), key('escape'), wait(300), ...away, shot('settings-done'),
  ] },
  { name: 'settings-no-ai', steps: [...start, ...click(...settings), wait(300), ...click(...section(3)), wait(800), ...away, shot('settings-no-ai')] },
  { name: 'settings-sync', steps: [
    ...start, ...click(...settings), wait(300), ...click(...section(1)), wait(500), ...away, shot('settings-sync-off'),
    tell('sync:state', { ...syncing({}), paired: false, peers: [] }), wait(400), shot('settings-looking'),
    tell('sync:state', { ...syncing({}), paired: false, listening: false, peers: [], error: 'Couldn’t start: something else is using it.' }), wait(400), shot('settings-sync-failed'),
    tell('sync:state', { ...syncing({}), nearby: [{ deviceId: 'n', name: 'Kitchen Mac' }], peers: [
      peer('a', {}), peer('b', { status: 'syncing', progress: { done: 312, total: 2400 } }), peer('c', { status: 'syncing' }), peer('d', { sending: true }), peer('e', { status: 'error', error: 'Couldn’t reach it.' }),
      peer('f', { online: false, lastSyncedAt: Date.now() - 4.7 * 60_000 }), peer('g', { online: false }), peer('h', { online: false, lastSyncedAt: null }),
    ] }), wait(700), shot('settings-peers'), { do: 'scroll', x: 750, y: 500, by: 2000 }, wait(400), shot('settings-peers-end'),
    ...click(1025, 710), wait(300), ...away, shot('settings-leaving'), ...click(930, 710), wait(300), ...away, shot('settings-staying'),
    tell('sync:state', syncing({})), wait(400), ...click(980, 321), wait(300), text(' two'), shot('settings-naming'), key('escape'), wait(300), tell('sync:state', syncing({})), ...away, shot('settings-named'), key('escape'), wait(300), ...away, shot('settings-sync-closed'),
  ] },
  { name: 'pairing', steps: [
    ...start, ...click(680, 150), wait(900), ...click(...settings), wait(300), ...away,
    ...['connecting', 'confirm', 'waiting', 'done', 'failed'].flatMap((phase) => [tell('sync:state', { ...syncing({}), outgoingPair: { deviceId: 'n', name: 'Kitchen Mac', phase, code: '482913', error: null } }), wait(300), shot(`pair-${phase}`)]),
    key('escape'), wait(600), shot('pair-escaped'),
    ...['ask', 'waiting'].flatMap((phase) => [tell('sync:state', { ...syncing({}), incomingPair: { session: 's', name: 'Kitchen Mac', code: '111711', phase } }), wait(300), shot(`paired-${phase}`)]),
    tell('sync:state', syncing({})), wait(300), shot('paired-over'),
  ] },
];
