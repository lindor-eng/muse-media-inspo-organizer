# Muse

A native Mac app for collecting, organizing, and searching design reference: images and short video clips alike. Written in Rust. Includes optional AI-powered auto-tagging and natural language search, powered by a bundled Ollama engine that runs entirely on-device.

**Supported formats:** JPG, PNG, GIF, WebP, SVG, TIFF, BMP, and MP4 / MOV / M4V video.

## Install

Download `Muse-Installer-<version>-arm64.pkg` from the [latest release](https://github.com/lindor-eng/muse-media-inspo-organizer/releases/latest) and open it. If you already have Muse, choose **File → Check for Updates…** instead.

Muse needs macOS 12 or later on Apple Silicon. It's signed and notarized by Apple. A Windows version is being tested and isn't released yet.

### Coming from 1.6.0 or earlier

Muse 2.0 replaces the Electron app with a native one. It opens the same library, so your images, boards, tags, settings and paired Macs carry over. Before 2.0 first opens your library, it saves a copy of the database beside it as `library-before-2.0.db`. Macs still on 1.6.0 keep syncing with Macs on 2.0.

## Browser Extension

`browser-extension/` has **Send to Muse**, a Chrome extension. Click its toolbar icon, hover over any image or video on a page, and click to add it to your library. To install it, choose **File → Install Browser Extension…** in Muse. Muse opens your browser's Extensions page and walks you through loading the extension. See [browser-extension/README.md](browser-extension/README.md).

## Sync Between Macs

Muse can keep its library the same on your other Macs while they're on the same network. Click the gear beside your name (or **Muse → Settings…**, ⌘,), turn on **Sync this library** on each Mac, then click **Pair…** on one of them and check that both show the same six digits. The two libraries merge; from then on images, videos, boards, tags, notes and AI descriptions sync both ways within seconds while both Macs have Muse open, and a Mac that was away catches up when it's back.

While a sync is running, double arrows spin beside your name; hover over them to see how many files are left. When it finishes, a toast says what changed (for example "412 added · 3 removed · 7 changed"). Syncing runs in the background and never stops you using Muse.

Only paired Macs can connect, and everything they send each other is encrypted. The first time sync is turned on, macOS asks to let Muse find devices on the local network; it needs that.

## Settings

The gear beside your name (or ⌘,) opens Settings:

- **General:** version, Check for Updates, whether Muse checks when it opens, release notes.
- **Sync:** see above.
- **Library:** where it's stored and how big it is, Export/Import Library, and emptying the Trash automatically after 7, 30 or 90 days.
- **AI:** engine and model status, Update AI Model, Re-analyze Library, whether new imports are described and tagged, and the defaults for similar images.
- **Browser extension:** install Send to Muse, switch it on or off, and pick the board captures go to.
- **Shortcuts:** every keyboard shortcut.

## AI Features (Optional)

The app bundles and manages its own Ollama server, so there's nothing to install or start by hand. On first launch it offers to download the two models it needs:

| Model | Size | Used for |
|-------|------|----------|
| `qwen3-vl:8b-instruct` | ~6 GB | Vision: auto-tagging, alt text, descriptions (stills and video alike) |
| `nomic-embed-text` | ~274 MB | Text embeddings for similarity + natural language search |

Models are stored in `~/Library/Application Support/Muse/ollama-models`. If you decline (or the download fails), the app works normally without the AI features, and you can retry any time from **File → Update AI Model…**.

If you already have an Ollama server on `127.0.0.1:11434`, the app attaches to it instead of spawning its own.

## Building from Source

You need a Mac with Apple Silicon and:

- **Rust** (stable; 1.101 is what it's tested with), from [rustup.rs](https://rustup.rs)
- **Node.js 22+**, for the fetch and packaging scripts
- **Xcode Command Line Tools** (`xcode-select --install`)

```bash
git clone https://github.com/lindor-eng/muse-media-inspo-organizer.git
cd muse-media-inspo-organizer

# libvips, which reads the images, comes from here
npm install

# The AI engine and the video decoder
npm run fetch:ollama
npm run fetch:ffmpeg

# Run Muse with a library of its own
cd native
MUSE_USER_DATA_DIR="$HOME/muse-dev" cargo run --release -p muse
```

A copy built this way won't start without `MUSE_USER_DATA_DIR`. That keeps it out of the library of the Muse you have installed.

Ollama and ffmpeg are pinned to a version and checksum, and are gitignored:

| Binary | Fetched into | By | First fetch |
|--------|--------------|----|-------------|
| Ollama engine | `resources/ollama/` | `scripts/fetch-ollama.mjs` | ~138 MB |
| ffmpeg | `resources/ffmpeg/` | `scripts/fetch-ffmpeg.mjs` | ~27 MB |

ffmpeg reads video on import: it makes the still shown in the grid, reads the clip's duration, and samples the frames the vision model describes. macOS plays the video itself.

### Commands

Run these in `native/`:

| Command | Description |
|---------|-------------|
| `cargo run --release -p muse` | Build and run Muse (set `MUSE_USER_DATA_DIR`, as above) |
| `cargo test --release` | Run the tests |
| `cargo clippy` / `cargo fmt` | Lint and format |
| `node parity/sync.mjs` | Check syncing between several libraries, including with 1.6.0 |
| `node package/mac.mjs --preview` | Build `Muse Preview.app`, which has its own library and can sit beside the real Muse |
| `node package/mac.mjs` | Build, sign and notarize the installer |

Packaging signs the app, so it needs Developer ID certificates; the installer also needs a notary profile. `package/mac.mjs` explains both.

## Project Structure

```
native/                  # Muse 2.0, in Rust
├── app/                 # The window: grid, focus view, sidebar, settings, menus
├── core/                # Everything else, without a window
│   └── src/
│       ├── db/          # SQLite schema and queries
│       ├── import.rs    # Import files, folders, zips, URLs and clipboard images
│       ├── video.rs     # ffmpeg: stills, duration, frames for the vision model
│       ├── ai/          # Ollama: descriptions, tags, embeddings, search
│       └── sync/        # Pairing and syncing between computers
├── package/             # Builds the apps and installers
├── parity/              # Compares 2.0 with 1.6.0 on the same library
├── vendor/              # Parts of GPUI with our changes, marked "Muse:"
└── PARITY.md            # What 1.6.0 does, and how each item was checked
browser-extension/       # Send to Muse
scripts/                 # Fetches Ollama and ffmpeg
src/                     # Muse 1.6.0, in Electron, kept to compare with
```

## Tech Stack

- **Rust**: the whole app
- **GPUI**: window and drawing, on the GPU
- **SQLite + sqlite-vec**: local database and vector search
- **libvips**: reading images and making thumbnails
- **AVFoundation**: video playback
- **ffmpeg**: bundled; stills, duration and frame sampling
- **Ollama + Qwen3-VL**: bundled on-device AI for auto-tagging and search

## Contributing

1. Fork the repo and clone it
2. Create a branch: `git checkout -b feature/my-feature`
3. Build and run Muse as described in [Building from Source](#building-from-source)
4. Make your changes in `native/`
5. Run `cargo fmt`, `cargo clippy` and `cargo test --release`
6. Commit, push to your fork, and open a pull request against `main`

### Notes for Contributors

- The library lives outside the repo, in `~/Library/Application Support/Muse/library` for the installed app: `library.db`, `originals/` and `thumbnails/`. All are created on first launch
- `library.db` keeps absolute paths. A copied library still points at the original's files, so don't test with one unless you've changed them
- The browser extension always sends to port 47821, which only one Muse can use at a time. Quit the installed one to try captures with yours
- Every push that changes `native/` is built and tried on Windows by GitHub Actions
- The bundled ffmpeg is a GPLv3 build (no `--enable-nonfree`). Distributing it obliges you to offer its corresponding source. Upstream build scripts and pins are documented at the top of `scripts/fetch-ffmpeg.mjs`. Never re-pin to an `--enable-nonfree` build: those can't be redistributed at all, and the fetch script fails if it detects one

## License

MIT
