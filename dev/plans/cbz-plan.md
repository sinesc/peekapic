# peekapic - CBZ Archive Support Plan

## Goal

Add support for viewing `.cbz` files (ZIP archives of images) with the same zoom, pan,
fullscreen, and navigation behavior as folders, without slowing down normal image viewing.

Requirements:
- Normal folder browsing ignores `.cbz` files.
- When a `.cbz` path is passed on the command line, browse only that archive's images.
- Read and decompress only the requested image and its preloaded neighbors.
- Use the ZIP central directory to get all entry metadata in one place; sort image entries
  by name using the existing locale-aware collation.
- Keep the UI thread free of archive I/O; archive listing and image decode stay on
  background threads.

Non-goals:
- Creating or modifying archives.
- Encrypted/password-protected ZIP entries (report a decode error).
- Formats other than ZIP-backed `.cbz` (e.g. `.cbr`/RAR).
- Extracting the archive to disk or preloading the whole archive.

## ZIP format decision

ZIP files have a centralized directory: the End of Central Directory (EOCD) record at the
end of the file gives the central directory offset and entry count, and the central
directory contains every entry's name, compression method, sizes, CRC and local-header
offset. Therefore:
- Listing requires reading only the file tail (last up to 65557 bytes to locate the EOCD)
  and the central directory, not the image data.
- Entries can be sorted by name before any image data is read.
- Fetching one image uses its central-directory metadata to read only the 30-byte local
  header plus that entry's compressed bytes.

## Dependencies

Add `flate2 = "1"` as a direct dependency. It is already in `Cargo.lock` as a transitive
dependency, so this adds no new crate to the build graph and no system dependency.

Implement the small ZIP reader in `src/archive.rs` instead of adding the `zip` crate:
only stored (method 0) and deflate (method 8) entries, central-directory parsing, and
read-only random access are needed.

## Data model

Create `src/archive.rs`:

```rust
pub struct Archive {
    pub path: PathBuf,
    pub file: std::fs::File,
    pub entries: Vec<Entry>, // sorted image entries only
}

pub struct Entry {
    pub name: String,
    pub local_header_offset: u64,
    pub compressed_size: u64,
    pub uncompressed_size: u64,
    pub method: u16,
}
```

Create an image identity used throughout the app instead of `PathBuf`:

```rust
#[derive(Clone)]
pub enum ImageRef {
    File(PathBuf),
    Zip { archive: Arc<Archive>, index: usize },
}
```

Implement `PartialEq`, `Eq`, `Hash` for `ImageRef`:
- `File(a) == File(b)` compares paths.
- `Zip` compares the archive path and entry index (does not require `Archive: PartialEq`).

`ImageRef::display_name()` returns the file name for `File`, or the entry's basename for
`Zip`. `ImageRef::key()`/the existing maps use `ImageRef` directly.

## Archive parser (`src/archive.rs`)

Open the archive once with `std::fs::File::open`. Use `std::os::unix::fs::FileExt::read_at`
with a helper `read_exact_at(file, buf, offset)` looping on partial reads.
`FileExt::read_at` takes `&File` and does not change the file offset, so all decode
threads share the same `Arc<Archive>` safely without mutexes and without reopening the
file for each image.

### EOCD and ZIP64

1. Read at most `min(file_len, 65557)` bytes from the end of the file.
2. Scan backward for the EOCD signature `0x06054b50`; prefer the last valid record whose
   comment length ends at the end of the file.
3. If central-directory entry count, size, or offset is saturated (`0xFFFF` /
   `0xFFFFFFFF`), read the ZIP64 EOCD locator immediately before the EOCD
   (`0x07064b50`), then the ZIP64 EOCD record at its offset, and use its 64-bit values.
4. Read the central directory in one allocation (`cd_size` bytes at `cd_offset`) and walk
   central file headers (`0x02014b50`). For each header read:
   - general-purpose flag and compression method,
   - compressed/uncompressed sizes and local-header offset,
   - filename length, extra length, comment length,
   - filename bytes (`String::from_utf8_lossy`),
   - ZIP64 extra field (`0x0001`) values when the corresponding header field is `0xFFFF`/
     `0xFFFFFFFF`.
5. Skip directories (name ends with `/`) and non-image entries. Keep image entries only
   when `ImageFormat::from_path(Path::new(&name)).is_ok()`.
6. Skip hidden/system clutter: any path component starting with `.`, and entries under
   `__MACOSX/` (also skip basenames starting with `._`).
7. Sort kept entries by `collate_key(&entry.name)` with raw-name byte tie-break so the
   archive uses the same locale-aware natural order as normal image files. No Nemo
   metadata is read for archives.
8. If no image entries remain, return a listing error (initial archive view exits non-zero);
   if parsing fails, report the error to the app.

Set each entry's `name` to the normalized archive path with `/` separators.

## Decoding one archive image

Add `decode_zip_entry(archive: &Archive, index: usize) -> Result<LoadedImage, String>` in
`src/loader.rs`:

1. Get central-directory metadata for the entry. If `general_purpose_flag & 1 != 0`
   (encrypted), return an error.
2. `read_exact_at` 30 bytes at `entry.local_header_offset`; validate local-header
   signature `0x04034b50`; read local filename length and extra length (offsets 26 and
   28, little-endian `u16`). Compute:
   ```rust
   let data_offset = entry.local_header_offset + 30 + name_len as u64 + extra_len as u64;
   ```
3. Allocate `compressed_size` bytes and `read_exact_at` exactly that range at `data_offset`.
4. Decompress:
   - method 0: use the bytes directly, require length == `uncompressed_size`;
   - method 8: `flate2::read::DeflateDecoder::new(&bytes[..])`, read into a `Vec` with
     capacity `min(uncompressed_size, usize::MAX as u64) as usize`;
   - any other method: error `"unsupported zip compression method"`.
5. Decode with `image::ImageReader::new(Cursor::new(bytes)).with_guessed_format()?.decode()`
   and convert to RGBA exactly as `decode_file` does.

No CRC verification is done; image decoding catches corrupt stored/deflate data. Do not
decompress neighbors while loading the current entry; the existing preload mechanism
handles neighbors.

## Listing integration

Rename/extend `ListingDone` in `src/listing.rs`:

```rust
pub struct ListingDone {
    pub items: Vec<ImageRef>,
    pub index: usize,
}
```

Folder mode (`scan_folder`) returns `ImageRef::File(path)` items. Its existing
`ImageFormat::from_path` filter already excludes `.cbz`, so no additional filter is
required; add an explicit test asserting a `.cbz` file is ignored.

Add `spawn_archive_listing(archive_path: PathBuf, proxy)` in `src/archive.rs` which runs
`open_archive` + filtering/sorting on a background thread and sends a new
`UserEvent::ArchiveListingDone(Result<ListingDone, String>)`.

Detection in `src/main.rs`:
- Determine `is_cbz` from the initial path's extension, ASCII case-insensitive
  (`cbz`).
- Canonicalize and validate the path as before.
- Pass `is_cbz` to `App::new`.

## App integration (`src/app.rs`)

Replace `PathBuf` keys and fields with `ImageRef`:
- `current: Option<ImageRef>` (initially `Some(ImageRef::File(path))` for normal images;
  `None` for an archive until the listing arrives),
- `listing: Option<Vec<ImageRef>>`,
- `pending: HashMap<ImageRef, u64>`,
- `cache: HashMap<ImageRef, Arc<LoadedImage>>`,
- `load_failed: HashSet<ImageRef>`,
- `NavState.target: Option<ImageRef>`,
- `DecodeMsg.path` becomes `DecodeMsg.source: ImageRef`.

Startup:
- Normal image: unchanged behavior (`spawn_listing` + immediately `spawn_decode` the
  initial image, never waiting for the folder scan).
- `.cbz`: call `spawn_archive_listing`; do not attempt to decode the `.cbz` path as an
  image and do not scan the containing folder.
- On `ArchiveListingDone`:
  - On error: print error and exit non-zero.
  - On success with empty entries: print error and exit non-zero.
  - On success: install `items`, set `index = 0`, set `current = Some(items[0])`, and
    spawn decode for `items[0]`. Then `preload_neighbors()` loads entries 1 and (if wrap)
    the last entry.
- Title: `peekapic - <display_name>` using `ImageRef::display_name()`.

`loader::spawn_decode(source: ImageRef, generation, proxy)` dispatches to `decode_file`
for `File` and `decode_zip_entry` for `Zip`. All existing navigation, cache eviction,
preloading, corrupt-image skipping, and generation checks work unchanged on `ImageRef`.

## Error handling

- Unreadable/invalid archive or archive with no images: error on stderr, exit non-zero
  when it is the initial file.
- Unsupported compression method or encrypted entry: treat as a failed image so navigation
  skips it like a corrupt file.
- Corrupt image data inside an entry: existing decode-error skip behavior applies.
- A `.cbz` inside a normal folder is never listed, so it cannot be navigated to.

## Tests

- Unit tests in `src/archive.rs`:
  - Build a small ZIP in memory/filesystem with store and deflate entries (write local
    headers, central directory, EOCD; use `flate2::write::DeflateEncoder`).
  - Verify EOCD/central-directory parsing, image filtering, hidden/`__MACOSX` skipping,
    locale-aware name sorting, and extraction of both stored and deflated entries.
  - Verify a non-image entry and directory entry are ignored.
- Unit test in `src/listing.rs`: a folder containing an image and `comic.cbz` lists only
  the image.
- Existing tests continue to pass.

Manual check on local Xvfb:
- Open a `.cbz` with several images, verify first sorted image appears, Right/Left navigate
  through archive entries only, window title shows the entry basename, zoom/pan/F11/ESC work,
  and corrupt entries are skipped.
- Open a normal folder containing a `.cbz` plus images; verify `.cbz` is ignored.
- Confirm a `.cbz` path passed on CLI does not browse sibling files in its folder.

## Open questions / defaults

Unless requested otherwise, this plan uses these defaults:
- Initial archive image is the first entry after name sorting.
- Nested folders inside an archive are included; entries are sorted by full archive path.
- Hidden entries, `__MACOSX/`, and `._*` files are skipped.
