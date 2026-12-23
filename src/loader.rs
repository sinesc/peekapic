use std::path::PathBuf;
use std::sync::Arc;

use winit::event_loop::EventLoopProxy;

use crate::UserEvent;

#[derive(Debug)]
pub struct LoadedImage {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

#[derive(Debug)]
pub struct DecodeMsg {
    pub generation: u64,
    pub path: PathBuf,
    pub result: Result<Arc<LoadedImage>, String>,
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

/// Decode on a background thread; the UI thread only uploads finished buffers.
pub fn spawn_decode(path: PathBuf, generation: u64, proxy: EventLoopProxy<UserEvent>) {
    std::thread::spawn(move || {
        let result = decode_file(&path).map(Arc::new);
        let _ = proxy.send_event(UserEvent::DecodeDone(DecodeMsg {
            generation,
            path,
            result,
        }));
    });
}
