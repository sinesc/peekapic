use std::fmt;
use std::fs::File;
use std::hash::{Hash, Hasher};
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use image::ImageFormat;
use winit::event_loop::EventLoopProxy;

use crate::UserEvent;
use crate::listing::ListingDone;
use crate::nemo::collate_key;

const EOCD_SIG: u32 = 0x06054b50;
const ZIP64_EOCD_LOCATOR_SIG: u32 = 0x07064b50;
const ZIP64_EOCD_SIG: u32 = 0x06064b50;
const CENTRAL_SIG: u32 = 0x02014b50;

#[derive(Debug)]
pub struct Entry {
    pub name: String,
    pub local_header_offset: u64,
    pub compressed_size: u64,
    pub uncompressed_size: u64,
    pub method: u16,
    pub flags: u16,
}

#[derive(Debug)]
pub struct Archive {
    pub path: PathBuf,
    pub file: File,
    pub entries: Vec<Entry>,
}

#[derive(Clone, Debug)]
pub enum ImageRef {
    File(PathBuf),
    Zip { archive: Arc<Archive>, index: usize },
}

impl ImageRef {
    pub fn display_name(&self) -> String {
        match self {
            ImageRef::File(path) => path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default(),
            ImageRef::Zip { archive, index } => archive
                .entries
                .get(*index)
                .and_then(|e| e.name.rsplit('/').next())
                .unwrap_or("")
                .to_string(),
        }
    }
}

impl fmt::Display for ImageRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ImageRef::File(path) => write!(f, "{}", path.display()),
            ImageRef::Zip { archive, index } => {
                let name = archive
                    .entries
                    .get(*index)
                    .map(|e| e.name.as_str())
                    .unwrap_or("?");
                write!(f, "{}[{}]", archive.path.display(), name)
            }
        }
    }
}

impl PartialEq for ImageRef {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (ImageRef::File(a), ImageRef::File(b)) => a == b,
            (
                ImageRef::Zip {
                    archive: a,
                    index: ai,
                },
                ImageRef::Zip {
                    archive: b,
                    index: bi,
                },
            ) => ai == bi && a.path == b.path,
            _ => false,
        }
    }
}

impl Eq for ImageRef {}

impl Hash for ImageRef {
    fn hash<H: Hasher>(&self, state: &mut H) {
        match self {
            ImageRef::File(path) => {
                0u8.hash(state);
                path.hash(state);
            }
            ImageRef::Zip { archive, index } => {
                1u8.hash(state);
                archive.path.hash(state);
                index.hash(state);
            }
        }
    }
}

fn le_u16(data: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes([data[offset], data[offset + 1]])
}

fn le_u32(data: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes([
        data[offset],
        data[offset + 1],
        data[offset + 2],
        data[offset + 3],
    ])
}

fn le_u64(data: &[u8], offset: usize) -> u64 {
    u64::from_le_bytes([
        data[offset],
        data[offset + 1],
        data[offset + 2],
        data[offset + 3],
        data[offset + 4],
        data[offset + 5],
        data[offset + 6],
        data[offset + 7],
    ])
}

pub fn read_exact_at(file: &File, buf: &mut [u8], offset: u64) -> Result<(), String> {
    let mut done = 0usize;
    while done < buf.len() {
        let n = file
            .read_at(&mut buf[done..], offset + done as u64)
            .map_err(|e| e.to_string())?;
        if n == 0 {
            return Err("unexpected end of zip file".to_string());
        }
        done += n;
    }
    Ok(())
}

fn hidden_or_system(name: &str) -> bool {
    name.split('/').any(|part| part.starts_with('.'))
        || name.split('/').any(|part| part == "__MACOSX")
}

struct CentralInfo {
    entries: u64,
    cd_size: u64,
    cd_offset: u64,
}

fn read_eocd(file: &File) -> Result<CentralInfo, String> {
    let file_len = file.metadata().map_err(|e| e.to_string())?.len();
    if file_len < 22 {
        return Err("not a valid zip archive".to_string());
    }
    let tail_len = file_len.min(22 + 65535) as usize;
    let tail_start = file_len - tail_len as u64;
    let mut tail = vec![0u8; tail_len];
    read_exact_at(file, &mut tail, tail_start)?;

    let mut found = None;
    let mut pos = tail_len - 22;
    loop {
        if le_u32(&tail, pos) == EOCD_SIG {
            let comment_len = le_u16(&tail, pos + 20) as usize;
            if pos + 22 + comment_len <= tail_len {
                found = Some(pos);
                break;
            }
        }
        if pos == 0 {
            break;
        }
        pos -= 1;
    }
    let pos = found.ok_or_else(|| "not a valid zip archive".to_string())?;

    let entries16 = le_u16(&tail, pos + 10) as u64;
    let cd_size32 = le_u32(&tail, pos + 12) as u64;
    let cd_offset32 = le_u32(&tail, pos + 16) as u64;

    if entries16 != 0xffff && cd_size32 != 0xffff_ffff && cd_offset32 != 0xffff_ffff {
        return Ok(CentralInfo {
            entries: entries16,
            cd_size: cd_size32,
            cd_offset: cd_offset32,
        });
    }

    let eocd_abs = tail_start + pos as u64;
    if eocd_abs < 20 {
        return Err("invalid zip64 archive".to_string());
    }
    let mut locator = [0u8; 20];
    read_exact_at(file, &mut locator, eocd_abs - 20)?;
    if le_u32(&locator, 0) != ZIP64_EOCD_LOCATOR_SIG {
        return Err("invalid zip64 locator".to_string());
    }
    let z64_offset = le_u64(&locator, 8);
    let mut z64 = [0u8; 56];
    read_exact_at(file, &mut z64, z64_offset)?;
    if le_u32(&z64, 0) != ZIP64_EOCD_SIG {
        return Err("invalid zip64 EOCD".to_string());
    }
    Ok(CentralInfo {
        entries: le_u64(&z64, 32),
        cd_size: le_u64(&z64, 40),
        cd_offset: le_u64(&z64, 48),
    })
}

pub fn open_archive(path: &Path) -> Result<Archive, String> {
    let file = File::open(path).map_err(|e| e.to_string())?;
    let info = read_eocd(&file)?;

    let cd_size = usize::try_from(info.cd_size)
        .map_err(|_| "zip central directory too large".to_string())?;
    let mut cd = vec![0u8; cd_size];
    read_exact_at(&file, &mut cd, info.cd_offset)?;

    let mut entries: Vec<(Entry, Vec<u8>)> = Vec::new();
    let mut pos = 0usize;
    for _ in 0..info.entries {
        if pos + 46 > cd.len() {
            return Err("truncated zip central directory".to_string());
        }
        if le_u32(&cd, pos) != CENTRAL_SIG {
            return Err("invalid zip central directory entry".to_string());
        }
        let flags = le_u16(&cd, pos + 8);
        let method = le_u16(&cd, pos + 10);
        let mut compressed_size = le_u32(&cd, pos + 20) as u64;
        let mut uncompressed_size = le_u32(&cd, pos + 24) as u64;
        let name_len = le_u16(&cd, pos + 28) as usize;
        let extra_len = le_u16(&cd, pos + 30) as usize;
        let comment_len = le_u16(&cd, pos + 32) as usize;
        let mut local_header_offset = le_u32(&cd, pos + 42) as u64;

        let name_start = pos + 46;
        let name_end = name_start + name_len;
        let extra_end = name_end + extra_len;
        let next = extra_end + comment_len;
        if next > cd.len() {
            return Err("truncated zip central directory entry".to_string());
        }

        let raw_name = cd[name_start..name_end].to_vec();
        let name = String::from_utf8_lossy(&raw_name).into_owned();

        if uncompressed_size == 0xffff_ffff
            || compressed_size == 0xffff_ffff
            || local_header_offset == 0xffff_ffff
        {
            let mut ep = name_end;
            while ep + 4 <= extra_end {
                let id = le_u16(&cd, ep);
                let sz = le_u16(&cd, ep + 2) as usize;
                let body = ep + 4;
                let body_end = body + sz;
                if body_end > extra_end {
                    break;
                }
                if id == 0x0001 {
                    let mut p = body;
                    if uncompressed_size == 0xffff_ffff && p + 8 <= body_end {
                        uncompressed_size = le_u64(&cd, p);
                        p += 8;
                    }
                    if compressed_size == 0xffff_ffff && p + 8 <= body_end {
                        compressed_size = le_u64(&cd, p);
                        p += 8;
                    }
                    if local_header_offset == 0xffff_ffff && p + 8 <= body_end {
                        local_header_offset = le_u64(&cd, p);
                    }
                    break;
                }
                ep = body_end;
            }
        }

        pos = next;

        if name.ends_with('/') || hidden_or_system(&name) {
            continue;
        }
        if ImageFormat::from_path(Path::new(&name)).is_err() {
            continue;
        }

        entries.push((
            Entry {
                name,
                local_header_offset,
                compressed_size,
                uncompressed_size,
                method,
                flags,
            },
            raw_name,
        ));
    }

    entries.sort_by(|(a, ar), (b, br)| {
        collate_key(&a.name)
            .cmp(&collate_key(&b.name))
            .then_with(|| ar.cmp(br))
    });

    let entries: Vec<Entry> = entries.into_iter().map(|(e, _)| e).collect();
    if entries.is_empty() {
        return Err("archive contains no images".to_string());
    }

    Ok(Archive {
        path: path.to_path_buf(),
        file,
        entries,
    })
}

pub fn spawn_archive_listing(path: PathBuf, proxy: EventLoopProxy<UserEvent>) {
    std::thread::spawn(move || {
        let result = open_archive(&path).map(|archive| {
            let archive = Arc::new(archive);
            let items = (0..archive.entries.len())
                .map(|index| ImageRef::Zip {
                    archive: archive.clone(),
                    index,
                })
                .collect();
            ListingDone { items, index: 0 }
        });
        let _ = proxy.send_event(UserEvent::ArchiveListingDone(result));
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Cursor, Write};

    fn build_zip(entries: &[(&str, &[u8], bool)]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut central = Vec::new();
        for (name, data, deflate) in entries {
            let offset = out.len() as u32;
            let method: u16 = if *deflate { 8 } else { 0 };
            let compressed = if *deflate {
                let mut enc =
                    flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
                enc.write_all(data).unwrap();
                enc.finish().unwrap()
            } else {
                data.to_vec()
            };
            let name_bytes = name.as_bytes();
            out.extend_from_slice(&0x04034b50u32.to_le_bytes());
            out.extend_from_slice(&20u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&method.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0u32.to_le_bytes());
            out.extend_from_slice(&(compressed.len() as u32).to_le_bytes());
            out.extend_from_slice(&(data.len() as u32).to_le_bytes());
            out.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(name_bytes);
            out.extend_from_slice(&compressed);

            central.extend_from_slice(&0x02014b50u32.to_le_bytes());
            central.extend_from_slice(&20u16.to_le_bytes());
            central.extend_from_slice(&20u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&method.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u32.to_le_bytes());
            central.extend_from_slice(&(compressed.len() as u32).to_le_bytes());
            central.extend_from_slice(&(data.len() as u32).to_le_bytes());
            central.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u32.to_le_bytes());
            central.extend_from_slice(&offset.to_le_bytes());
            central.extend_from_slice(name_bytes);
        }
        let cd_offset = out.len() as u32;
        let cd_size = central.len() as u32;
        out.extend_from_slice(&central);
        out.extend_from_slice(&0x06054b50u32.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        out.extend_from_slice(&cd_size.to_le_bytes());
        out.extend_from_slice(&cd_offset.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out
    }

    fn png_bytes() -> Vec<u8> {
        let img = image::RgbaImage::from_pixel(2, 1, image::Rgba([255, 0, 0, 255]));
        let mut out = Vec::new();
        image::DynamicImage::ImageRgba8(img)
            .write_to(&mut Cursor::new(&mut out), ImageFormat::Png)
            .unwrap();
        out
    }

    fn temp_path(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "peekapic-archive-test-{}-{}",
            std::process::id(),
            name
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("test.cbz")
    }

    #[test]
    fn parses_filters_and_decodes_entries() {
        let png = png_bytes();
        let zip = build_zip(&[
            ("dir/", b"", false),
            (".hidden.png", &png, false),
            ("__MACOSX/x.png", &png, false),
            ("b.png", &png, false),
            ("a.png", &png, true),
            ("note.txt", b"hello", false),
        ]);
        let path = temp_path("parse");
        std::fs::write(&path, &zip).unwrap();
        let archive = open_archive(&path).unwrap();
        let names: Vec<&str> = archive.entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["a.png", "b.png"]);
        assert_eq!(archive.entries[0].method, 8);
        assert_eq!(archive.entries[1].method, 0);

        let ref_a = ImageRef::Zip {
            archive: Arc::new(archive),
            index: 0,
        };
        let img = crate::loader::decode_image(&ref_a).unwrap();
        assert_eq!((img.width, img.height), (2, 1));
        assert_eq!(&img.rgba[..4], &[255, 0, 0, 255]);

        if let ImageRef::Zip { archive, .. } = &ref_a {
            let img_b = crate::loader::decode_image(&ImageRef::Zip {
                archive: archive.clone(),
                index: 1,
            })
            .unwrap();
            assert_eq!((img_b.width, img_b.height), (2, 1));
        }
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }
}
