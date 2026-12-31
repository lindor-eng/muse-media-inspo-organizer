// Gives Muse Preview (`node package/mac.mjs --preview`) a copy of the real library to be tried on, with
// its settings and AI models. The files share their blocks, so it takes no room until they change.
//
//   node package/preview-library.mjs           makes the copy
//   node package/preview-library.mjs --again   throws away the preview's and makes a new one
//
// The real library is only read. Pairing isn't copied: the other Mac would take the preview for this one.
import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';

const support = path.join(os.homedir(), 'Library/Application Support');
const from = path.join(support, 'Muse');
const to = path.join(support, 'Muse Preview');
const library = path.join(from, 'library/library.db');
const stop = (why) => { console.error(why); process.exit(1); };

if (!fs.existsSync(library)) stop(`There's no library in ${from}.`);
/** Whether something has it open: a copy made while it's being written to could be half of one thing and half of another. */
const isOpen = (file) => { try { return execFileSync('lsof', ['-t', file], { encoding: 'utf-8', stdio: ['ignore', 'pipe', 'ignore'] }).trim() !== ''; } catch { return false; } };
if (isOpen(library)) stop('Quit Muse first, so its library isn\'t copied while it\'s being changed.');
if (isOpen(path.join(to, 'library/library.db'))) stop('Quit Muse Preview first.');
if (fs.existsSync(to)) {
  if (!process.argv.includes('--again')) stop(`${to} is already there. Use --again to replace it.`);
  fs.rmSync(to, { recursive: true });
}

const making = fs.mkdtempSync(path.join(support, 'Muse Preview '));
try {
  for (const part of ['library', 'ollama-models', 'preferences.json', 'Preferences', 'Local Storage']) {
    if (fs.existsSync(path.join(from, part))) execFileSync('cp', ['-cR', path.join(from, part), making]);
  }
  const quoted = (text) => `'${text.replaceAll("'", "''")}'`;
  const sql = (text) => execFileSync('sqlite3', ['-bail', path.join(making, 'library/library.db'), text], { encoding: 'utf-8', maxBuffer: 1 << 30 }).trim();
  // It keeps where each file is in full, so untouched the copy would go on using the real pictures.
  const inside = (column) => `substr(${column}, 1, ${from.length + 1}) = ${quoted(`${from}/`)}`;
  const moved = (column) => `${column} = CASE WHEN ${inside(column)} THEN ${quoted(to)} || substr(${column}, ${from.length + 1}) ELSE ${column} END`;
  // On what looks like another computer, sync gives the library an identity of its own.
  sql(`BEGIN; UPDATE images SET ${moved('original_path')}, ${moved('thumbnail_path')}; UPDATE settings SET value = 'copied' WHERE key = 'sync_machine_id'; COMMIT;`);
  const paths = sql('SELECT original_path FROM images UNION ALL SELECT thumbnail_path FROM images WHERE thumbnail_path IS NOT NULL').split('\n').filter(Boolean);
  const wrong = paths.filter((file) => !file.startsWith(`${to}/`));
  if (wrong.length || sql('.dump').includes(`${from}/`)) throw new Error(`the copy still uses the real library's files: ${wrong[0] ?? 'somewhere'}`);
  const missing = paths.filter((file) => !fs.existsSync(file.replace(to, making)));
  fs.renameSync(making, to);
  console.log(`${to}: ${paths.length} files${missing.length ? `, ${missing.length} of them missing in the real library too` : ''}`);
} catch (e) {
  fs.rmSync(making, { recursive: true, force: true });
  stop(`The copy wasn't made: ${e.message}`);
}
