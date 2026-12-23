# peekapic - Fast image viewer (Linux / Rust) - Implementation Plan

## Goal

Minimal, fast, chrome-less image viewer. Invoked from a file manager with an image path.
Displays the image scaled-to-fit, supports windowed/fullscreen, mouse zoom at cursor, pan,
prev/next navigation in the folder using the file manager's (Nemo) sort order.

Hard requirements:
- Show the initial image immediately; never wait for the folder listing to start decoding/rendering.
- Folder scan + sort runs on a background thread and never blocks the UI.
- Fast on large folders and network shares: one `read_dir` pass, no per-file `stat` unless the
  Nemo sort key requires it (size/type/mtime), no recursive traversal, no non-image files.
- Navigation (Left/Right, mouse buttons 4/5) is a no-op until the sorted list + current index are known.
- Preload previous/next image.

## Dependencies

```toml
[dependencies]
winit = "0.30"        # window, input, fullscreen, event loop
wgpu = "26"           # GPU textured quad: zoom/pan in shader, no CPU rescale per frame
pollster = "0.4"      # block on wgpu futures
bytemuck = { version = "1", features = ["derive"] }
image = "0.25"        # default features: png, jpeg + free extras (gif, bmp, tiff, webp, ico, ...)
gio = "0.20"          # read Nemo/GVfs folder metadata (sort order) without spawning processes
```

No other crates. `glib` comes with `gio` and links libglib (needed for one FFI collation call).

Rationale:
- `wgpu`: decoded image is uploaded once as a texture; zoom/pan is a uniform (scale, offset), so
  interaction is smooth even for very large images and resizes are free. Compile time is acceptable.
- `image`: decodes PNG/JPEG and, with default features, several more formats at zero extra effort.
- `gio`: Nemo stores per-folder view settings as GVfs metadata on the directory. Querying it via
  libgio is the only reliable, fast way to match Nemo's ordering. No shelling out.

## Supported formats

Use `image::ImageFormat::from_path(path)`; a file is a candidate if it returns `Ok(_)`. This covers
all formats enabled by the `image` crate's default features (in addition to png/jpeg: gif, bmp, ico,
tiff, webp, tga, pnm, dds, hdr, exr, farbfeld, qoi, avif if enabled by image defaults). Do not add
format-specific dependencies. Decoding uses `image::ImageReader::open(path)?.with_guessed_format()?.decode()?

- `from_path` is used for listing (fast, extension only).
- Decode sniffs content, so mislabeled extensions still work; list membership is extension-based.

## Config

File: `$XDG_CONFIG_HOME/peekapic/settings.ini` (fallback `~/.config/peekapic/settings.ini`).
Created with parent directories on first save. Tiny hand-written parser/writer (no dependency):

```ini
[view]
mode = windowed        # or fullscreen
width = 1280
height = 720
wrap = false           # true: next on last image wraps to first, prev on first wraps to last
```

- Read at startup; missing/invalid file or values -> defaults `windowed`, 1280x720, `wrap = false`.
- `wrap` is a user-editable setting; written back with its current value on every save.
- `width`/`height` store the **windowed** inner size. Save on exit (window close, ESC) and when
  toggling view mode: if currently windowed use current inner size, else keep the last known
  windowed size (tracked whenever the window is windowed and on every resize event).
- `mode` saved as the mode active at exit.
- Config module exposes `Settings { mode: ViewMode, width: u32, height: u32, wrap: bool }` with `load()` / `save()`.
- Atomics: write to `settings.ini.tmp` and `rename` to avoid truncation.

## Module layout

```
src/
  main.rs        CLI arg, Settings load, event loop bootstrap
  config.rs      Settings load/save (INI)
  nemo.rs        GVfs metadata query -> SortSpec
  listing.rs     background folder scan + sort + current-index lookup
  loader.rs      background decode + next/prev preload cache
  app.rs         winit ApplicationHandler, state machine, input mapping
  render.rs      wgpu surface, texture upload, shader pipelined quad
  transform.rs   fit / zoom-at-cursor / pan math (unit-testable)
```

## Nemo sort order

Nemo (tested version: 6.6.3) stores per-folder sort settings as GVfs metadata on the directory
(backing store `~/.local/share/gvfs-metadata`); reading it via libgio does not require touching
that database directly. Query once, in the listing thread, before reading entries:

```rust
let attrs = "metadata::nemo-icon-view-sort-by,metadata::nemo-icon-view-sort-reversed,\
             metadata::nemo-list-view-sort-by,metadata::nemo-list-view-sort-reversed";
let info = gio::File::for_path(dir).query_info(attrs, gio::FileQueryInfoFlags::NONE, None::<&gio::Cancellable>)?;
let attr = |n: &str| info.attribute_string(n).map(|s| s.to_string());
```

- Determine `sort_by`: first non-empty of `icon-view-sort-by`, `list-view-sort-by`; else `"name"`.
  Map known Nemo values (`name`, `size`, `type`, `mtime`, `detailed_type`); unknown -> `name`.
- `reversed` parse bool (also check list-view key as fallback); default false.
- Folders-first: Nemo's default is directories before files. We only list files anyway, so this
  can never affect the order of images. Skip directories.
- Sorting:
  - `name`: locale/`natural` collation matching Nemo, via GLib:

    ```rust
    // glib is linked by gio.
    extern "C" {
        fn g_utf8_collate_key_for_filename(s: *const std::os::raw::c_char, len: isize) -> *mut std::os::raw::c_char;
        fn g_free(p: *mut std::ffi::c_void);
    }
    // Precompute one collation key per file name, compare byte-wise (CStr bytes).
    // Key is computed once per file, then the sort is a cheap byte comparison.
    ```
  - `size`: `std::fs::metadata(path).len()` (only stat when this sort key is active).
  - `type`: compare extension first, then name collation.
  - `mtime`: `metadata.modified()`.
  - `detailed_type`: fall back to `type` (Nemo's detailed type is MIME-based; extension ordering
    is the practical equivalent for image files).
  - Apply `reversed` by reversing the comparator (not the vec), so ties stay deterministic.
  - Tie-breaker: name collation key, then raw name. Final order must be total.
- Hidden files (`name.starts_with('.')`) are skipped (Nemo hides them by default).
- Verification step during implementation: run `gio info -a 'metadata::*' <some-folder>` for a
  folder sorted in Nemo 6.6.3 to confirm exact key names/values; adjust the attribute list in
  `nemo.rs` if needed. This is isolated to that module.

## Background folder listing

```rust
pub enum ListingMsg { Done { paths: Vec<PathBuf>, index: Option<usize> } }

pub fn spawn_listing(current: PathBuf, tx: mpsc::Sender<ListingMsg>) -> JoinHandle<()>
```

- `current` is the canonicalized path of the initial image. Parent directory is the folder.
- Thread: query Nemo sort spec -> `read_dir` -> keep regular files whose extension
  `ImageFormat::from_path` accepts and name doesn't start with `.` -> sort -> find index of
  `current` in sorted list. If not found (e.g. Nemo reorders by something we approximate),
  insert the current path at the comparator's correct position so the anchor always exists.
- Send `Done` over `mpsc::channel`. Main thread polls the receiver in `about_to_wait`
  (`try_recv`) and/or uses `EventLoopProxy::send_event(AppEvent::ListingDone(msg))` so the event
  loop wakes up immediately. Use the proxy variant: no polling, instant wake.
- Note: sorting with `name` uses collation keys computed from UTF-8 lossy names; non-UTF-8 names
  fall back to `OsStrExt::as_bytes` for the raw tie-breaker.
- The thread owns everything; no locks shared with the UI.

State on UI side: `Listing { paths: Option<Vec<PathBuf>>, index: usize, current: PathBuf }`.
Navigation while `paths.is_none()`: ignored.

## Image loading and preloading

All decoding happens on background threads; main thread only uploads ready RGBA buffers to the GPU.

```rust
pub struct LoadedImage { pub size: (u32, u32), pub rgba: Vec<u8> }

pub fn spawn_decode(path: PathBuf, generation: u64, tx: Sender<DecodeMsg>)
// DecodeMsg { generation, path, result: Result<LoadedImage, String> }
```

Cache: `HashMap<PathBuf, LoadedImage>` with at most 3 entries (current, prev, next).
- On launching the current image: spawn decode immediately (do not wait for listing).
- When listing arrives: determine `prev`/`next` and spawn decodes for both.
- On navigation to `new_current`: if cached, show it immediately; otherwise spawn decode for it.
  In all cases cancel/drop stale work logically via a monotonically increasing `generation`:
  results whose generation is older than the current one are ignored (previous/next prefetches
  use the current generation; navigation increments it). Drop decoded buffers not in
  `{current, prev, next}` after successful switch.
- `image::ImageReader::open(path)?.with_guessed_format()?.decode()?.to_rgba8()` then extract
  `(width, height, into_raw_vec())`. Explicitly set up the reader so `with_guessed_format`
  overrides the extension when needed.
- On a successful image switch: reset view transform to "fit" for the new image's dimensions.

### Error handling and skipping

A file that fails to decode is never shown. Print a warning to stderr and continue in the
navigation direction: images `1 (ok), 2 (bad), 3 (bad), 4 (ok)`, pressing Right on 1 attempts 2,
skips it on decode error, attempts 3, skips it, attempts 4 and displays it. Same logic in reverse
for Left. Skipping only applies once the folder listing is available.

Navigation is implemented as an in-flight state on the UI side:

```rust
struct NavState {
    generation: u64,   // increments on every new nav request; stale decode results are ignored
    direction: i8,     // -1 = prev, +1 = next
    target: usize,     // candidate being decoded/attempted
    attempts: usize,   // number of candidates tried for this request
}
```

On a nav key/button press from current index `i`:
1. Compute next index `j = i + direction`, wrapping when `settings.wrap` is true (otherwise
   stop if out of bounds and keep the current image).
2. If `j` is cached and valid, show it immediately.
3. Otherwise start a decode for `j` (cached prefetch results are reused). On success switch to it.
   On decode error, if `attempts < paths.len()` advance `j` in the same direction (wrapping if
   enabled) and try the next candidate. If the whole list has been attempted without success
   (`attempts == paths.len()`), stop: keep showing the current image, clear in-flight nav state.
   This guarantees termination when all images are bad, independent of `wrap`.
4. While a nav request is in flight, the current image stays displayed; further nav input
   increments `generation`, abandons the in-flight request, and starts over from the current
   index. Preload results belonging to an abandoned request are dropped if stale.

If the initial image fails to decode: print the error and exit non-zero (no image was ever shown).
Preloading of prev/next never triggers skipping; a failed preload just means that candidate will
be decoded on demand when navigation reaches it.

## View transform (transform.rs)

Coordinate spaces: image pixels (origin top-left), window physical pixels (origin top-left).
State:

```rust
pub struct View {
    pub scale: f64,          // window px per image px
    pub offset: (f64, f64),  // window px position of image origin
    pub fit: bool,           // true until user zooms/pans
}
```

Fit:

```rust
let s = (win_w / img_w).min(win_h / img_h);
let offset = ((win_w - img_w * s) / 2.0, (win_h - img_h * s) / 2.0);
```

Zoom at cursor `p = (x, y)` with factor `f` (wheel up = in). Clamp scale to
`[fit_scale * 0.05, fit_scale * 200.0]` (i.e. down to 5% of fit, up to 200x fit):

```rust
let new_scale = (view.scale * f).clamp(min_scale, max_scale);
let k = new_scale / view.scale;
view.offset.0 = p.0 - (p.0 - view.offset.0) * k;
view.offset.1 = p.1 - (p.1 - view.offset.1) * k;
view.scale = new_scale;
view.fit = false;
```

- Wheel: factor `1.125_f64.powf(delta_y)`; `LineDelta.y` in lines, `PixelDelta.y` divided by 50.
  (Scroll "up"/positive = zoom in, standard for image viewers.)
- Pan: while any of Left/Middle/Right mouse button is held, `offset += cursor_delta`; sets `fit=false`.
- While `view.fit` is true, window resize recomputes fit. After manual zoom/pan, resize keeps
  scale and offset unchanged.
- Rendering uses `(scale, offset)` directly; conversion to clip space happens in the vertex
  shader, so no CPU work per frame.

## Renderer (render.rs)

- `wgpu` instance/surface/adapter/device/queue created once; surface config `Rgba8UnormSrgb`
  (fall back to first supported format if unsupported, or choose from `surface_caps.formats`).
  Present mode `AutoVsync` (Fifo fallback).
- Full-screen triangle or quad with per-frame uniform buffer:

  ```rust
  #[repr(C)]
  #[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
  struct Uniforms { scale: [f32; 2], offset: [f32; 2], } // pixel-space transform
  ```

  Vertex shader maps image quad corners via uniform to NDC:
  `ndc.x = (img_px.x * scale.x + offset.x) / win_w * 2 - 1`, `ndc.y = 1 - (...)/win_h*2`.
  Fragment shader samples a `rgba8unorm-srgb` texture with linear filtering; sampler clamp-to-edge.
  Offset/scale and window size are in physical pixels; winit's `CursorMoved` position and
  `WindowEvent::Resized`/`inner_size()` are already physical pixels, so no HiDPI conversion is
  needed. Texture size is the image's pixel dimensions.
- Image texture: create `wgpu::Texture` + bind group on each new image (drop the previous one).
  Clear to black between images; render on `RedrawRequested` only (plus request_redraw after
  input changes).
- Surface error `Lost`/`Outdated`: reconfigure and continue; `OutOfMemory`/`Outdated` handling
  as wgpu examples do.

## App / input (app.rs)

`ApplicationHandler` (winit 0.30) holding `Arc<Window>`, renderer, view state, listing state,
loader state, settings.

Startup (`main`):
1. Parse one positional CLI arg (path). No arg or unreadable path -> stderr + exit 2.
2. Load `Settings`.
3. Create window with title "peekapic", inner size = settings width/height (windowed); if
   `mode == fullscreen`, start windowed then set `Fullscreen::Borderless(None)` once the window
   is created (or set at creation). Track `last_windowed_size`.
4. Immediately spawn decode of the initial image (generation 0) and spawn the listing thread.
5. Enter event loop. The window shows black until the first decode completes.

Input mapping:
- `Esc` (pressed): save settings (current mode + last windowed size) and exit.
- `F11` (pressed) or double-click with Left button: toggle windowed <-> borderless fullscreen.
  - Enter fullscreen: `set_fullscreen(Some(Fullscreen::Borderless(None)))`, keep `last_windowed_size`.
  - Leave fullscreen: `set_fullscreen(None)` and `request_inner_size(last_windowed_size)`.
  - Double-click detector: button 1 press, previous press within 400 ms and < 5 px movement
    (physical coords) -> toggle. (Winit 0.30 exposes no click count.)
- Mouse wheel (`MouseScrollDelta`): zoom at current cursor position (transform above).
- `MouseInput` Left/Middle/Right pressed -> start drag, released -> stop drag. All three pan.
- `CursorMoved`: if dragging, pan by delta; update stored cursor pos.
- `MouseButton::Back` / `Forward` (X11 buttons 8/9, i.e. "4"/"5") pressed: prev / next.
- `KeyboardInput` Left/Right pressed: prev / next. Ignore key repeats for navigation
  (`event.repeat`).
- `WindowEvent::CloseRequested`: save settings, exit.
- `Resized` / scale factor change: update surface, refit if `view.fit`.
- Navigation: uses the skipping in-flight mechanism above; wraps only when `settings.wrap` is true.
  On switch: `index = target`, reset view to fit, render, update preload targets.

Settings save points: on exit and after toggling mode; window size is taken from the current
window when windowed, otherwise from `last_windowed_size` (updated on every resize while windowed).

## Tests

Unit tests (no display/GPU required):
- `config.rs`: round-trip write/read in a temp dir; defaults on missing/corrupt file.
- `transform.rs`: fit calculation, zoom-at-cursor keeps the image point under cursor fixed
  (within epsilon), clamping, pan updates offsets, refit-on-resize only when `fit`.
- `nemo.rs` / sorting: comparator ordering for name (natural/collation sample like `img2` < `img10`),
  size, mtime, reversed, tie-break totality; hidden-file and extension filtering.
- Navigation index stepping helper (unit-testable pure function): next/prev with wrap on/off,
  and skipping over a set of bad indices terminates after `paths.len()` attempts and returns `None`
  when all candidates are bad.
- `config.rs`: `wrap` round-trip and default.

Manual / integration checks (on a machine with X11/Wayland):
- Launch with a large network-folder image: image appears before listing completes; navigation
  works after listing arrives.
- Order matches Nemo on folders sorted by name asc/desc, size, and mtime.
- Double-click, F11, ESC, drag with each mouse button, wheel zoom anchoring, button 4/5 nav.
- Config persists across restart (mode, window size).

## Confirmed decisions

1. Nemo 6.6.3; sort metadata comes from the GVfs metadata store. Exact key names are verified at
   implementation time via `gio info -a 'metadata::*' <folder>`.
2. Zoom direction: wheel up = zoom in, no modifier.
3. Bad images are skipped in the navigation direction; a full failed pass over the folder stops
   and keeps the current image.
4. Left-button pans and double-click toggles fullscreen (tiny pan on double-click is accepted).
5. Navigation wraps only when `wrap = true` in `settings.ini`; default is off.
6. Mouse buttons 4/5 are the browser-style back/forward thumb buttons
   (`MouseButton::Back`/`Forward`, X11 buttons 8/9).
