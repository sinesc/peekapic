use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SortBy {
    Name,
    Size,
    Type,
    Mtime,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SortSpec {
    pub by: SortBy,
    pub reversed: bool,
}

impl Default for SortSpec {
    fn default() -> Self {
        Self {
            by: SortBy::Name,
            reversed: false,
        }
    }
}

unsafe extern "C" {
    fn g_utf8_collate_key_for_filename(s: *const c_char, len: isize) -> *mut c_char;
    fn g_free(p: *mut c_void);
    fn setlocale(category: c_int, locale: *const c_char) -> *mut c_char;
}

/// Initialize the C locale from the environment so GLib collation respects
/// the user's LC_COLLATE setting, matching Nemo.
pub fn init_locale() {
    // LC_ALL on glibc/Linux.
    const LC_ALL: c_int = 6;
    unsafe {
        setlocale(LC_ALL, b"\0".as_ptr() as *const c_char);
    }
}

/// Locale-aware natural collation key, matching Nemo's name sorting.
pub fn collate_key(name: &str) -> Vec<u8> {
    let Ok(c) = CString::new(name) else {
        return name.as_bytes().to_vec();
    };
    unsafe {
        let ptr = g_utf8_collate_key_for_filename(c.as_ptr(), -1);
        if ptr.is_null() {
            return name.as_bytes().to_vec();
        }
        let key = CStr::from_ptr(ptr).to_bytes().to_vec();
        g_free(ptr as *mut c_void);
        key
    }
}

use gio::prelude::FileExt;

fn query_attr(info: &gio::FileInfo, attr: &str) -> Option<String> {
    info.attribute_string(attr).map(|s| s.to_string())
}

/// Read the per-folder sort settings Nemo stores as GVfs metadata.
pub fn query_sort_spec(dir: &Path) -> SortSpec {
    let attrs = "metadata::nemo-list-view-sort-column,metadata::nemo-list-view-sort-reversed,\
                 metadata::nemo-icon-view-sort-by,metadata::nemo-icon-view-sort-reversed";
    let file = gio::File::for_path(dir);
    let info = match file.query_info(attrs, gio::FileQueryInfoFlags::NONE, None::<&gio::Cancellable>) {
        Ok(i) => i,
        Err(_) => return SortSpec::default(),
    };

    // Nemo keeps separate settings for list and icon view. Prefer the list
    // view metadata when it is present; otherwise fall back to icon view.
    let (sort_raw, rev_raw) = match query_attr(&info, "metadata::nemo-list-view-sort-column")
        .filter(|s| !s.is_empty())
    {
        Some(s) => (
            Some(s),
            query_attr(&info, "metadata::nemo-list-view-sort-reversed"),
        ),
        None => (
            query_attr(&info, "metadata::nemo-icon-view-sort-by").filter(|s| !s.is_empty()),
            query_attr(&info, "metadata::nemo-icon-view-sort-reversed"),
        ),
    };

    let by = match sort_raw.as_deref() {
        Some("size") => SortBy::Size,
        Some("type") | Some("detailed_type") | Some("mime_type") | Some("extension") => SortBy::Type,
        Some("date_modified")
        | Some("date_modified_with_time")
        | Some("date_created")
        | Some("date_created_with_time")
        | Some("date_accessed")
        | Some("mtime")
        | Some("modification date")
        | Some("modification_time") => SortBy::Mtime,
        _ => SortBy::Name,
    };

    let reversed = matches!(rev_raw.as_deref(), Some("true") | Some("1"));

    SortSpec { by, reversed }
}
