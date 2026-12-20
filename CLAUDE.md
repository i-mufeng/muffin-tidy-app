# Muffin Tidy desktop development

Muffin Tidy is a Windows-first Tauri 2 desktop application for reviewing photos and videos. A user picks a folder or imports copies from a connected phone, marks or removes items from the working set, then previews or performs a copy-only export. The Vue 3 interface uses Pinia, TypeScript, Vite and Tailwind v4. UI messages and most Rust comments are in Chinese.

## Build and test

Run commands from the app repository root. The Tauri hooks use Bun and the frontend lockfile is `bun.lock`.

- `bun install --frozen-lockfile` installs dependencies.
- `bun run tauri dev` starts the native app with Vite on port 1420. `bun run dev` launches only the frontend.
- `bun run test` checks the media queues and the working set.
- `bunx playwright install chromium` prepares Chromium. `bun run test:browser` launches a local Vite server and runs all `tests/*.browser.mjs` suites with simulated IPC.
- `bun run build` performs type checking and builds the frontend.
- `cargo test --manifest-path src-tauri/Cargo.toml --locked --all-targets` runs the native tests. See [large-library testing](docs/scan-responsiveness.md) for the opt-in stress case.
- `bun run tauri build --no-bundle -- --locked` builds the standalone executable. The Windows runtime requires WebView2.

## Architecture

- `src/App.vue` selects the active view from the project phase. The Pinia store in `src/stores/project.ts` goes through idle, scanning, preloading and ready. The initial preheat covers at most 48 items.
- `src/stores/workset.ts` tracks edits by original path and member revision. Removal is reversible and affects only the working set. On regrouping, a removed member excludes its whole pair. Only fully marked pairs qualify for the marked-only export.
- `src/components/ThumbnailGrid.vue` virtualizes rows with virtua. `src/composables/useThumbQueue.ts` limits active thumbnail and preview requests to four and one respectively. Two native jobs share the decoding budget.
- `src-tauri/src/lib.rs` handles IPC and keeps an active scan separate from the pending scan. `scan_directory` sends batches of up to 256 records through `onFiles`, including the final empty batch for an empty folder. Only after receiving the generation and mapping the final batch does the frontend call `commit_scan`. Cancelling a refresh preserves the active scan.
- Rust serializes media fields in snake case. TypeScript maps them to camel case. Keep the `img`, `vdo`, `lpo` and `apple`, `android`, `huawei` values synchronized. A dual-file revision joins the two single-file revisions with `+`.
- `scanner.rs` reads metadata and classifies files. `livephoto.rs` reads XMP, MakerNote and QuickTime structures. `thumb.rs` provides 320 px thumbnails and 2048 px previews. HEIC and camera RAW support depends on Windows WIC. Decoding failures are surfaced to the user.
- `stream.rs` serves videos via `mtidy-video` and embedded MP4 data via `mtidy-mphoto`. The frontend uses `convertFileSrc`. Range reads use at most 2 MiB. Preview and stream access is restricted to scanned media with a matching revision.
- `portable.rs` uses Windows Shell COM on STA threads. Only verified completed import sessions may be scanned directly. Successful imports are temporary copies. Cancelled or failed operations check directory ownership before cleanup.

## Export and recovery

`ExportDialog.vue` invokes `export_files` with the selected working set. Rust checks the current scan and the chosen target. The source and target must be disjoint. Archive mode names files by month, timestamp and sequence. Flat mode keeps original names when available.

`export.rs` compares SHA-256 values for the batch and candidate target names. Only matching media files belong to a group. An XMP sidecar by itself reserves the name. Staged files are read back before exclusive commit. A whole pair requires two separate commits. When interrupted, keep the originals and retry using the same naming rules and deduplication.

A dry run creates no destination files or log. A real export attempts to save a unique `muffin-tidy-export-*.log` under the target and returns any log failure as a warning. Logs contain source paths. The native reveal commands only open the most recent export directory or its log.

## Conventions

- **Custom titlebar:** window runs with `decorations: false`; `TitleBar.vue` provides the drag region (`data-tauri-drag-region`) and min/max/close controls. Window permissions are enumerated in `capabilities/default.json` — new window ops need a matching `core:window:*` permission there.
- **Theming:** dark-only, all colors are CSS variables in `src/style.css` (`--bg-base`, `--accent`, `--marked`, …). Use the variables, don't hardcode hex.
- **Frontend naming (from global rules):** folders `kebab-case`, Vue components `PascalCase.vue`, composables/utils `camelCase.ts`.
- `src-tauri/target/` is build output — ignore it when searching.
