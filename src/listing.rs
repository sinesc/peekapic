use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use image::ImageFormat;
use winit::event_loop::EventLoopProxy;

use crate::UserEvent;
use crate::archive::ImageRef;
use crate::nemo::{SortBy, SortSpec, collate_key, query_sort_spec};

#[derive(Debug)]
pub struct ListingDone {
    pub items: Vec<ImageRef>,
    pub index: usize,
}

struct Entry {
    path: PathBuf,
    raw_name: Vec<u8>,
    name_key: Vec<u8>,
    size: u64,
    mtime: Option<SystemTime>,
    ext: String,
}

fn name_key(name: &str) -> Vec<u8> {
    collate_key(name)
}

fn cmp_entries(a: &Entry, b: &Entry, spec: SortSpec) -> std::cmp::Ordering {
    let primary = match spec.by {
        SortBy::Name => a.name_key.cmp(&b.name_key),
        SortBy::Size => a.size.cmp(&b.size),
        SortBy::Type => a
            .ext
            .cmp(&b.ext)
            .then_with(|| a.name_key.cmp(&b.name_key)),
        SortBy::Mtime => a.mtime.cmp(&b.mtime),
    };
    let primary = match spec.by {
        SortBy::Name => primary,
        SortBy::Size | SortBy::Type | SortBy::Mtime => {
            primary.then_with(|| a.name_key.cmp(&b.name_key))
        }
    };
    let primary = primary.then_with(|| a.raw_name.cmp(&b.raw_name));
    if spec.reversed {
        primary.reverse()
    } else {
        primary
    }
}

fn make_entry(path: PathBuf, need_stat: bool) -> Entry {
    let file_name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let raw_name = path
        .file_name()
        .map(|n| n.as_bytes().to_vec())
        .unwrap_or_default();
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    let (size, mtime) = if need_stat {
        match fs::metadata(&path) {
            Ok(m) => (m.len(), m.modified().ok()),
            Err(_) => (0, None),
        }
    } else {
        (0, None)
    };
    Entry {
        path,
        raw_name,
        name_key: name_key(&file_name),
        size,
        mtime,
        ext,
    }
}

/// Read the folder, keep candidate image files, sort them using the Nemo sort spec.
pub fn scan_folder(dir: &Path, current: &Path) -> ListingDone {
    let spec: SortSpec = query_sort_spec(dir);
    let need_stat = !matches!(spec.by, SortBy::Name);

    let mut entries: Vec<Entry> = Vec::new();
    if let Ok(rd) = fs::read_dir(dir) {
        for dent in rd.flatten() {
            let Ok(ft) = dent.file_type() else { continue };
            if !ft.is_file() {
                continue;
            }
            let name = dent.file_name();
            let name_bytes = name.as_bytes();
            if name_bytes.first() == Some(&b'.') {
                continue;
            }
            let path = dent.path();
            if ImageFormat::from_path(&path).is_err() {
                continue;
            }
            entries.push(make_entry(path, need_stat));
        }
    }

    entries.sort_by(|a, b| cmp_entries(a, b, spec));

    let mut paths: Vec<PathBuf> = entries.into_iter().map(|e| e.path).collect();
    let index = match paths.iter().position(|p| p == current) {
        Some(i) => i,
        None => {
            paths.push(current.to_path_buf());
            let mut all: Vec<Entry> = paths
                .into_iter()
                .map(|p| make_entry(p, need_stat))
                .collect();
            all.sort_by(|a, b| cmp_entries(a, b, spec));
            let idx = all
                .iter()
                .position(|e| e.path == current)
                .unwrap_or(0);
            paths = all.into_iter().map(|e| e.path).collect();
            idx
        }
    };

    ListingDone {
        items: paths.into_iter().map(ImageRef::File).collect(),
        index,
    }
}

/// Spawn the folder scan on a background thread; never blocks the UI.
pub fn spawn_listing(dir: PathBuf, current: PathBuf, proxy: EventLoopProxy<UserEvent>) {
    std::thread::spawn(move || {
        let done = scan_folder(&dir, &current);
        let _ = proxy.send_event(UserEvent::ListingDone(done));
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(name: &str, size: u64, mtime: Option<SystemTime>, ext: &str) -> Entry {
        Entry {
            path: PathBuf::from(name),
            raw_name: name.as_bytes().to_vec(),
            name_key: name_key(name),
            size,
            mtime,
            ext: ext.to_string(),
        }
    }

    #[test]
    fn natural_name_order() {
        let spec = SortSpec {
            by: SortBy::Name,
            reversed: false,
        };
        let mut v = vec![
            entry("img10.png", 0, None, "png"),
            entry("img2.png", 0, None, "png"),
            entry("img1.png", 0, None, "png"),
        ];
        v.sort_by(|a, b| cmp_entries(a, b, spec));
        let names: Vec<_> = v.iter().map(|e| e.path.to_str().unwrap()).collect();
        assert_eq!(names, ["img1.png", "img2.png", "img10.png"]);

        let rev = SortSpec {
            by: SortBy::Name,
            reversed: true,
        };
        let mut v2 = vec![
            entry("img10.png", 0, None, "png"),
            entry("img2.png", 0, None, "png"),
            entry("img1.png", 0, None, "png"),
        ];
        v2.sort_by(|a, b| cmp_entries(a, b, rev));
        let names: Vec<_> = v2.iter().map(|e| e.path.to_str().unwrap()).collect();
        assert_eq!(names, ["img10.png", "img2.png", "img1.png"]);
    }

    #[test]
    fn size_and_type_order() {
        let spec = SortSpec {
            by: SortBy::Size,
            reversed: false,
        };
        let mut v = vec![
            entry("b.png", 200, None, "png"),
            entry("a.png", 100, None, "png"),
            entry("c.png", 100, None, "png"),
        ];
        v.sort_by(|a, b| cmp_entries(a, b, spec));
        let names: Vec<_> = v.iter().map(|e| e.path.to_str().unwrap()).collect();
        assert_eq!(names, ["a.png", "c.png", "b.png"]);

        let spec = SortSpec {
            by: SortBy::Type,
            reversed: false,
        };
        let mut v = vec![
            entry("z.png", 0, None, "png"),
            entry("a.jpg", 0, None, "jpg"),
        ];
        v.sort_by(|a, b| cmp_entries(a, b, spec));
        let names: Vec<_> = v.iter().map(|e| e.path.to_str().unwrap()).collect();
        assert_eq!(names, ["a.jpg", "z.png"]);
    }
    #[test]
    fn folder_scan_ignores_cbz() {
        let dir = std::env::temp_dir().join(format!("peekapic-listing-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let image = dir.join("a.png");
        let cbz = dir.join("comic.cbz");
        fs::write(&image, b"x").unwrap();
        fs::write(&cbz, b"x").unwrap();
        let done = scan_folder(&dir, &image);
        assert_eq!(done.items, vec![ImageRef::File(image)]);
        assert_eq!(done.index, 0);
        let _ = fs::remove_dir_all(&dir);
    }

}
