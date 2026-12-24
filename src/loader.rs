use std::io::{Cursor, Read};
use std::path::PathBuf;
use std::sync::Arc;

use winit::event_loop::EventLoopProxy;

use crate::UserEvent;
use crate::archive::{Archive, ImageRef, read_exact_at};

#[derive(Debug)]
pub struct LoadedImage {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

#[derive(Debug)]
pub struct DecodeMsg {
    pub generation: u64,
    pub source: ImageRef,
    pub result: Result<Arc<LoadedImage>, String>,
}

fn decode_bytes(bytes: Vec<u8>) -> Result<LoadedImage, String> {
    let reader = image::ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|e| e.to_string())?;
    let img = reader.decode().map_err(|e| e.to_string())?;
    let rgba = img.to_rgba8();
    let (width, height) = rgba.dimensions();
    Ok(LoadedImage {
        width,
        height,
        rgba: rgba.into_raw(),
    })
}

pub fn decode_file(path: &PathBuf) -> Result<LoadedImage, String> {
    let reader = image::ImageReader::open(path)
        .map_err(|e| e.to_string())?
        .with_guessed_format()
        .map_err(|e| e.to_string())?;
    let img = reader.decode().map_err(|e| e.to_string())?;
    let rgba = img.to_rgba8();
    let (width, height) = rgba.dimensions();
    Ok(LoadedImage {
        width,
        height,
        rgba: rgba.into_raw(),
    })
}

fn decode_zip_entry(archive: &Archive, index: usize) -> Result<LoadedImage, String> {
    let entry = archive
        .entries
        .get(index)
        .ok_or_else(|| "invalid archive entry".to_string())?;
    if entry.flags & 1 != 0 {
        return Err("encrypted zip entry".to_string());
    }

    let mut local = [0u8; 30];
    read_exact_at(&archive.file, &mut local, entry.local_header_offset)?;
    if u32::from_le_bytes([local[0], local[1], local[2], local[3]]) != 0x04034b50 {
        return Err("invalid zip local header".to_string());
    }
    let name_len = u16::from_le_bytes([local[26], local[27]]) as u64;
    let extra_len = u16::from_le_bytes([local[28], local[29]]) as u64;
    let data_offset = entry
        .local_header_offset
        .checked_add(30)
        .and_then(|v| v.checked_add(name_len))
        .and_then(|v| v.checked_add(extra_len))
        .ok_or_else(|| "invalid zip data offset".to_string())?;

    let compressed_len =
        usize::try_from(entry.compressed_size).map_err(|_| "zip entry too large".to_string())?;
    let mut compressed = vec![0u8; compressed_len];
    read_exact_at(&archive.file, &mut compressed, data_offset)?;

    let raw = match entry.method {
        0 => {
            if entry.compressed_size != entry.uncompressed_size {
                return Err("invalid stored zip entry size".to_string());
            }
            compressed
        }
        8 => {
            let expected =
                usize::try_from(entry.uncompressed_size).unwrap_or(usize::MAX);
            let mut out = Vec::with_capacity(expected.min(16 * 1024 * 1024));
            let mut decoder = flate2::read::DeflateDecoder::new(&compressed[..]);
            decoder
                .read_to_end(&mut out)
                .map_err(|e| e.to_string())?;
            if out.len() as u64 != entry.uncompressed_size {
                return Err("invalid deflated zip entry size".to_string());
            }
            out
        }
        method => return Err(format!("unsupported zip compression method {method}")),
    };

    decode_bytes(raw)
}

pub fn decode_image(source: &ImageRef) -> Result<LoadedImage, String> {
    match source {
        ImageRef::File(path) => decode_file(path),
        ImageRef::Zip { archive, index } => decode_zip_entry(archive, *index),
    }
}

/// Decode on a background thread; the UI thread only uploads finished buffers.
pub fn spawn_decode(source: ImageRef, generation: u64, proxy: EventLoopProxy<UserEvent>) {
    std::thread::spawn(move || {
        let result = decode_image(&source).map(Arc::new);
        let _ = proxy.send_event(UserEvent::DecodeDone(DecodeMsg {
            generation,
            source,
            result,
        }));
    });
}
