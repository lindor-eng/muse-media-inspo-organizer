// What `window.mjs` does to both windows, and when it takes a picture. Places are in points.

export const click = (x, y, more = {}) => [{ do: 'move', x, y }, { do: 'down', x, y, ...more }, { do: 'up', x, y, ...more }];
export const right = (x, y) => click(x, y, { right: true });
export const wait = (ms) => ({ do: 'wait', ms });
export const shot = (name) => ({ shot: name });
export const key = (key) => ({ do: 'key', key });
export const type = (text) => ({ do: 'type', text });
/** Nothing there to be hovered. */
const away = [{ do: 'move', x: 700, y: 20 }, wait(300)];
const start = [wait(1500), ...away];
const [settings, board, more] = [[186, 24], [100, 213], [213, 213]];

export const scenes = [
  { name: 'main', steps: [...start, shot('main'), { do: 'scroll', x: 700, y: 400, by: 700 }, wait(600), shot('scrolled'), { do: 'scroll', x: 700, y: 400, by: 9000 }, wait(600), shot('bottom')] },
  { name: 'sidebar', steps: [
    ...start, ...click(...more), wait(400), ...away, shot('nested'),
    ...click(...board), wait(600), ...away, shot('board'),
    ...click(90, 141), wait(600), ...away, shot('trash'),
    ...right(90, 141), wait(200), shot('trash-menu'), key('escape'), ...click(700, 20), wait(200),
    ...click(60, 183), wait(400), ...away, shot('boards-collapsed'),
    ...click(60, 183), wait(500), ...right(...board), wait(200), shot('board-menu'),
    ...click(140, 230), wait(300), shot('renaming'), type('Screens'), key('enter'), wait(500), ...away, shot('renamed'),
  ] },
  { name: 'empty', steps: [...start, ...click(100, 309), wait(600), ...away, shot('empty'), { do: 'move', x: 212, y: 24 }, wait(500), shot('help')] },
  { name: 'cards', steps: [
    ...start, { do: 'move', x: 400, y: 150 }, wait(300), shot('hovered'),
    { do: 'hold', keys: 'cmd' }, wait(200), shot('picking'),
    ...click(400, 150), ...click(730, 150), ...away, shot('picked'), { do: 'hold', keys: '' }, wait(200),
    ...right(730, 150), wait(300), shot('menu-many'),
    ...click(790, 192), wait(300), shot('menu-tags'), type('po'), wait(300), shot('menu-suggestions'),
    key('escape'), wait(200), shot('menu-escaped'), ...click(700, 20), wait(200),
    ...right(1000, 700), wait(300), shot('menu-low'),
  ] },
  { name: 'sizes', steps: [...start, key('='), key('='), key('='), wait(500), shot('bigger'), ...Array(7).fill(key('-')), wait(700), shot('smallest'), ...click(1200, 24), type('water'), wait(200), shot('typed')] },
  { name: 'drops', steps: [...start, { do: 'over', x: 700, y: 400 }, wait(400), shot('over'), { do: 'leave' }, wait(400), shot('left')] },
];
