mod app;
mod config;
mod focus;
mod listing;
mod loader;
mod nemo;
mod render;
mod transform;

use std::path::PathBuf;

use winit::event_loop::EventLoop;

use crate::app::App;
use crate::config::Settings;
use crate::listing::ListingDone;
use crate::loader::DecodeMsg;

pub enum UserEvent {
    ListingDone(ListingDone),
    DecodeDone(DecodeMsg),
}

fn main() {
    nemo::init_locale();
    let mut args = std::env::args_os().skip(1);
    let Some(arg) = args.next() else {
        eprintln!("usage: peekapic <image>");
        std::process::exit(2);
    };
    if args.next().is_some() {
        eprintln!("usage: peekapic <image>");
        std::process::exit(2);
    }
    let path = PathBuf::from(arg);
    let path = match path.canonicalize() {
        Ok(p) => p,
        Err(e) => {
            eprintln!("peekapic: cannot open {}: {e}", path.display());
            std::process::exit(2);
        }
    };

    let settings = Settings::load();
    let event_loop = match EventLoop::<UserEvent>::with_user_event().build() {
        Ok(el) => el,
        Err(e) => {
            eprintln!("peekapic: cannot create event loop: {e}");
            std::process::exit(1);
        }
    };
    let proxy = event_loop.create_proxy();
    let mut app = App::new(proxy, settings, path);
    app.start();
    if let Err(e) = event_loop.run_app(&mut app) {
        eprintln!("peekapic: event loop error: {e}");
        std::process::exit(1);
    }
}
