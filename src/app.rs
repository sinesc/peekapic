use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use winit::application::ApplicationHandler;
use winit::dpi::{PhysicalPosition, PhysicalSize};
use winit::event::{ElementState, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, EventLoopProxy};
use winit::keyboard::{Key, NamedKey};
use winit::window::{Fullscreen, Window, WindowId};

use crate::UserEvent;
use crate::archive::{ImageRef, spawn_archive_listing};
use crate::config::{Settings, ViewMode};
use crate::listing::{ListingDone, spawn_listing};
use crate::loader::{DecodeMsg, LoadedImage, spawn_decode};
use crate::render::Renderer;
use crate::transform::View;

const DOUBLE_CLICK_MS: u128 = 400;
const DOUBLE_CLICK_DIST: f64 = 5.0;

fn step(cur: usize, dir: i8, len: usize, wrap: bool) -> Option<usize> {
    if len == 0 {
        return None;
    }
    let next = cur as i64 + dir as i64;
    if next < 0 || next >= len as i64 {
        if wrap {
            let n = len as i64;
            Some(((next % n + n) % n) as usize)
        } else {
            None
        }
    } else {
        Some(next as usize)
    }
}

struct NavState {
    direction: i8,
    cursor_index: usize,
    attempts: usize,
    target: Option<ImageRef>,
}

pub struct App {
    proxy: EventLoopProxy<UserEvent>,
    settings: Settings,
    initial: PathBuf,
    is_cbz: bool,

    window: Option<Arc<Window>>,
    renderer: Option<Renderer>,

    image: Option<Arc<LoadedImage>>,
    view: View,

    listing: Option<Vec<ImageRef>>,
    index: usize,
    current: Option<ImageRef>,

    generation: u64,
    cache: HashMap<ImageRef, Arc<LoadedImage>>,
    pending: HashMap<ImageRef, u64>,
    nav: Option<NavState>,
    load_failed: HashSet<ImageRef>,

    cursor: PhysicalPosition<f64>,
    dragging: bool,
    last_click: Option<(Instant, PhysicalPosition<f64>)>,

    last_windowed_size: PhysicalSize<u32>,
    mode: ViewMode,
    started: bool,
    focus_pending: bool,
}

impl App {
    pub fn new(
        proxy: EventLoopProxy<UserEvent>,
        settings: Settings,
        initial: PathBuf,
        is_cbz: bool,
    ) -> Self {
        let current = if is_cbz {
            None
        } else {
            Some(ImageRef::File(initial.clone()))
        };
        Self {
            proxy,
            settings,
            current,
            initial,
            is_cbz,
            window: None,
            renderer: None,
            image: None,
            view: View {
                scale: 1.0,
                offset: (0.0, 0.0),
                fit: true,
            },
            listing: None,
            index: 0,
            generation: 0,
            cache: HashMap::new(),
            pending: HashMap::new(),
            nav: None,
            load_failed: HashSet::new(),
            cursor: PhysicalPosition::new(0.0, 0.0),
            dragging: false,
            last_click: None,
            last_windowed_size: PhysicalSize::new(settings.width, settings.height),
            mode: settings.mode,
            started: false,
            focus_pending: false,
        }
    }

    /// Spawn initial decode and folder scan. Called once before the event loop runs.
    pub fn start(&mut self) {
        if self.started {
            return;
        }
        self.started = true;
        if self.is_cbz {
            spawn_archive_listing(self.initial.clone(), self.proxy.clone());
            return;
        }
        let dir = self
            .initial
            .parent()
            .map(|p| p.to_path_buf())
            .unwrap_or_else(|| PathBuf::from("/"));
        spawn_listing(dir, self.initial.clone(), self.proxy.clone());
        let source = ImageRef::File(self.initial.clone());
        self.pending.insert(source.clone(), self.generation);
        spawn_decode(source, self.generation, self.proxy.clone());
    }

    fn window_size(&self) -> (u32, u32) {
        self.window
            .as_ref()
            .map(|w| {
                let s = w.inner_size();
                (s.width.max(1), s.height.max(1))
            })
            .unwrap_or((self.settings.width, self.settings.height))
    }

    fn set_zoom(&mut self, scale: f64) {
        let Some(img) = &self.image else { return };
        let (w, h) = self.window_size();
        self.view = View::at_scale(
            w as f64,
            h as f64,
            img.width as f64,
            img.height as f64,
            scale,
        );
        if let Some(win) = &self.window {
            win.request_redraw();
        }
    }

    fn zoom_to_fit(&mut self) {
        let Some(img) = &self.image else { return };
        let (w, h) = self.window_size();
        self.view = View::fit_image_with_limits(
            w as f64,
            h as f64,
            img.width as f64,
            img.height as f64,
            self.settings.max_zoom_100,
            self.settings.min_zoom_100,
        );
        if let Some(win) = &self.window {
            win.request_redraw();
        }
    }

    fn display_image(&mut self, img: Arc<LoadedImage>) {
        let (w, h) = self.window_size();
        self.view = View::fit_image_with_limits(
            w as f64,
            h as f64,
            img.width as f64,
            img.height as f64,
            self.settings.max_zoom_100,
            self.settings.min_zoom_100,
        );
        if let Some(r) = &mut self.renderer {
            r.upload_image(img.width, img.height, &img.rgba);
        }
        self.image = Some(img);
        if let Some(win) = &self.window {
            let name = self
                .current
                .as_ref()
                .map(ImageRef::display_name)
                .unwrap_or_default();
            win.set_title(&format!("peekapic - {name}"));
            win.request_redraw();
        }
    }

    fn show_index(&mut self, index: usize, img: Arc<LoadedImage>) {
        let Some(paths) = &self.listing else { return };
        if index >= paths.len() {
            return;
        }
        self.index = index;
        self.current = Some(paths[index].clone());
        self.display_image(img);
        self.preload_neighbors();
    }

    fn neighbor_indices(&self) -> Vec<usize> {
        let Some(paths) = &self.listing else {
            return Vec::new();
        };
        let mut out = vec![self.index];
        for dir in [-1i8, 1i8] {
            if let Some(i) = step(self.index, dir, paths.len(), self.settings.wrap) {
                if !out.contains(&i) {
                    out.push(i);
                }
            }
        }
        out
    }

    fn preload_neighbors(&mut self) {
        let indices = self.neighbor_indices();
        let Some(paths) = &self.listing else { return };
        let mut keep: HashSet<ImageRef> = HashSet::new();
        for idx in &indices {
            if let Some(p) = paths.get(*idx) {
                keep.insert(p.clone());
            }
        }
        for idx in indices {
            let Some(path) = paths.get(idx).cloned() else {
                continue;
            };
            if Some(&path) == self.current.as_ref()
                || self.cache.contains_key(&path)
                || self.load_failed.contains(&path)
            {
                continue;
            }
            if self.pending.get(&path) == Some(&self.generation) {
                continue;
            }
            self.pending.insert(path.clone(), self.generation);
            spawn_decode(path, self.generation, self.proxy.clone());
        }
        self.cache.retain(|p, _| keep.contains(p));
    }

    fn request_nav(&mut self, dir: i8) {
        let Some(paths) = &self.listing else { return };
        if paths.is_empty() {
            return;
        }
        self.generation += 1;
        self.nav = Some(NavState {
            direction: dir,
            cursor_index: self.index,
            attempts: 0,
            target: None,
        });
        self.advance_nav();
    }

    fn advance_nav(&mut self) {
        let Some(paths) = &self.listing else {
            self.nav = None;
            return;
        };
        let n = paths.len();
        let Some(nav) = self.nav.as_mut() else { return };
        if nav.attempts >= n {
            self.nav = None;
            return;
        }
        let Some(next) = step(nav.cursor_index, nav.direction, n, self.settings.wrap) else {
            self.nav = None;
            return;
        };
        let path = paths[next].clone();
        nav.cursor_index = next;
        nav.attempts += 1;
        nav.target = Some(path.clone());

        if let Some(img) = self.cache.get(&path).cloned() {
            self.show_index(next, img);
            self.nav = None;
            return;
        }
        if self.load_failed.contains(&path) {
            self.advance_nav();
            return;
        }
        if self.pending.get(&path) == Some(&self.generation) {
            // Wait for the in-flight decode; it is handled as the nav target.
            return;
        }
        self.pending.insert(path.clone(), self.generation);
        spawn_decode(path, self.generation, self.proxy.clone());
    }

    fn on_decode(&mut self, msg: DecodeMsg) {
        self.pending.remove(&msg.source);
        let is_current = Some(&msg.source) == self.current.as_ref();
        if msg.generation != self.generation && !is_current {
            return;
        }
        match msg.result {
            Ok(img) => {
                if self.nav.as_ref().and_then(|n| n.target.as_ref()) == Some(&msg.source) {
                    let index = self.nav.as_ref().unwrap().cursor_index;
                    self.cache.insert(msg.source.clone(), img.clone());
                    self.show_index(index, img);
                    self.nav = None;
                    return;
                }
                if is_current {
                    self.cache.insert(msg.source.clone(), img.clone());
                    self.display_image(img);
                    self.preload_neighbors();
                    return;
                }
                self.cache.insert(msg.source, img);
            }
            Err(e) => {
                eprintln!("peekapic: cannot decode {}: {}", msg.source, e);
                if self.nav.as_ref().and_then(|n| n.target.as_ref()) == Some(&msg.source) {
                    self.load_failed.insert(msg.source.clone());
                    self.advance_nav();
                    return;
                }
                if is_current && self.image.is_none() {
                    eprintln!("peekapic: initial image could not be loaded");
                    std::process::exit(1);
                }
                self.load_failed.insert(msg.source);
            }
        }
    }

    fn on_listing(&mut self, done: ListingDone) {
        self.index = done.index;
        self.current = done.items.get(done.index).cloned();
        self.listing = Some(done.items);
        if self.is_cbz && self.image.is_none() {
            if let Some(source) = self.current.clone() {
                if self.pending.get(&source) != Some(&self.generation) {
                    self.pending.insert(source.clone(), self.generation);
                    spawn_decode(source, self.generation, self.proxy.clone());
                }
            }
        }
        self.preload_neighbors();
    }

    fn toggle_fullscreen(&mut self) {
        let Some(win) = &self.window else { return };
        match self.mode {
            ViewMode::Windowed => {
                let s = win.inner_size();
                if s.width > 0 && s.height > 0 {
                    self.last_windowed_size = s;
                }
                win.set_fullscreen(Some(Fullscreen::Borderless(None)));
                self.mode = ViewMode::Fullscreen;
            }
            ViewMode::Fullscreen => {
                win.set_fullscreen(None);
                let _ = win.request_inner_size(self.last_windowed_size);
                self.mode = ViewMode::Windowed;
            }
        }
        self.settings.mode = self.mode;
        self.save_settings();
    }

    fn save_settings(&mut self) {
        if self.mode == ViewMode::Windowed {
            let s = self.last_windowed_size;
            if s.width > 0 && s.height > 0 {
                self.settings.width = s.width;
                self.settings.height = s.height;
            }
        }
        self.settings.mode = self.mode;
        if let Err(e) = self.settings.save() {
            eprintln!("peekapic: cannot save settings: {e}");
        }
    }

    fn exit(&mut self, event_loop: &ActiveEventLoop) {
        self.save_settings();
        event_loop.exit();
    }
}

impl ApplicationHandler<UserEvent> for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        let attrs = Window::default_attributes()
            .with_title("peekapic")
            .with_inner_size(self.last_windowed_size)
            .with_min_inner_size(PhysicalSize::new(200, 200))
            .with_visible(false);
        let win = match event_loop.create_window(attrs) {
            Ok(w) => Arc::new(w),
            Err(e) => {
                eprintln!("peekapic: cannot create window: {e}");
                event_loop.exit();
                return;
            }
        };
        if self.mode == ViewMode::Fullscreen {
            win.set_fullscreen(Some(Fullscreen::Borderless(None)));
        }
        let renderer = match pollster::block_on(Renderer::new(win.clone(), event_loop.owned_display_handle())) {
            Ok(r) => r,
            Err(e) => {
                eprintln!("peekapic: renderer init failed: {e}");
                event_loop.exit();
                return;
            }
        };
        self.focus_pending = true;
        self.renderer = Some(renderer);
        self.window = Some(win);
        if let Some(img) = self.image.clone() {
            if let Some(r) = &mut self.renderer {
                r.upload_image(img.width, img.height, &img.rgba);
            }
        }
        if let Some(win) = &self.window {
            crate::focus::set_black_background(win);
            win.set_visible(true);
            win.request_redraw();
        }
    }

    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        _window_id: WindowId,
        event: WindowEvent,
    ) {
        match event {
            WindowEvent::CloseRequested => self.exit(event_loop),
            WindowEvent::Resized(size) => {
                if self.mode == ViewMode::Windowed && size.width > 0 && size.height > 0 {
                    self.last_windowed_size = size;
                }
                if let Some(r) = &mut self.renderer {
                    r.resize(size.width, size.height);
                }
                if self.view.fit {
                    if let Some(img) = &self.image {
                        self.view = View::fit_image_with_limits(
                            size.width.max(1) as f64,
                            size.height.max(1) as f64,
                            img.width as f64,
                            img.height as f64,
                            self.settings.max_zoom_100,
                            self.settings.min_zoom_100,
                        );
                    }
                }
                if let Some(win) = &self.window {
                    win.request_redraw();
                }
            }
            WindowEvent::RedrawRequested => {
                if self.focus_pending {
                    self.focus_pending = false;
                    if let Some(win) = &self.window {
                        crate::focus::activate(win);
                    }
                }
                if let Some(r) = &mut self.renderer {
                    r.render(self.view.scale, self.view.offset);
                }
            }
            WindowEvent::CursorMoved { position, .. } => {
                if self.dragging {
                    let dx = position.x - self.cursor.x;
                    let dy = position.y - self.cursor.y;
                    if dx != 0.0 || dy != 0.0 {
                        self.view.pan(dx, dy);
                        if let Some(win) = &self.window {
                            win.request_redraw();
                        }
                    }
                }
                self.cursor = position;
            }
            WindowEvent::MouseInput { state, button, .. } => match button {
                MouseButton::Left | MouseButton::Middle | MouseButton::Right => {
                    match state {
                        ElementState::Pressed => {
                            if button == MouseButton::Right
                                && self.settings.exit_on_right_click
                            {
                                self.exit(event_loop);
                                return;
                            }
                            if button == MouseButton::Left {
                                let now = Instant::now();
                                let is_double = self.last_click.is_some_and(|(t, p)| {
                                    now.duration_since(t).as_millis() <= DOUBLE_CLICK_MS
                                        && (p.x - self.cursor.x).abs() <= DOUBLE_CLICK_DIST
                                        && (p.y - self.cursor.y).abs() <= DOUBLE_CLICK_DIST
                                });
                                if is_double {
                                    self.last_click = None;
                                    self.toggle_fullscreen();
                                } else {
                                    self.last_click = Some((now, self.cursor));
                                }
                            }
                            self.dragging = true;
                        }
                        ElementState::Released => {
                            self.dragging = false;
                        }
                    }
                }
                MouseButton::Back => {
                    if state == ElementState::Pressed {
                        self.request_nav(-1);
                    }
                }
                MouseButton::Forward => {
                    if state == ElementState::Pressed {
                        self.request_nav(1);
                    }
                }
                _ => {}
            },
            WindowEvent::MouseWheel { delta, .. } => {
                let d = match delta {
                    MouseScrollDelta::LineDelta(_, y) => y as f64,
                    MouseScrollDelta::PixelDelta(p) => p.y / 50.0,
                };
                if d != 0.0 {
                    if let Some(img) = &self.image {
                        let (w, h) = self.window_size();
                        self.view.zoom_at(
                            (self.cursor.x, self.cursor.y),
                            1.125f64.powf(d),
                            w as f64,
                            h as f64,
                            img.width as f64,
                            img.height as f64,
                        );
                        if let Some(win) = &self.window {
                            win.request_redraw();
                        }
                    }
                }
            }
            WindowEvent::KeyboardInput { event, .. } => {
                if event.state != ElementState::Pressed || event.repeat {
                    return;
                }
                match event.logical_key {
                    Key::Named(NamedKey::Escape) => self.exit(event_loop),
                    Key::Named(NamedKey::F11) => self.toggle_fullscreen(),
                    Key::Named(NamedKey::ArrowLeft) => self.request_nav(-1),
                    Key::Named(NamedKey::ArrowRight) => self.request_nav(1),
                    Key::Character(ref c) => match c.as_str() {
                        "0" => self.zoom_to_fit(),
                        "1" => self.set_zoom(1.0),
                        "2" => self.set_zoom(0.5),
                        "3" => self.set_zoom(0.25),
                        "4" => self.set_zoom(0.125),
                        "5" => self.set_zoom(0.0625),
                        _ => {}
                    },
                    _ => {}
                }
            }
            _ => {}
        }
    }

    fn user_event(&mut self, _event_loop: &ActiveEventLoop, event: UserEvent) {
        match event {
            UserEvent::ListingDone(done) => self.on_listing(done),
            UserEvent::ArchiveListingDone(result) => match result {
                Ok(done) => self.on_listing(done),
                Err(e) => {
                    eprintln!("peekapic: cannot open archive: {e}");
                    std::process::exit(1);
                }
            },
            UserEvent::DecodeDone(msg) => self.on_decode(msg),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn step_no_wrap() {
        assert_eq!(step(0, -1, 3, false), None);
        assert_eq!(step(2, 1, 3, false), None);
        assert_eq!(step(1, 1, 3, false), Some(2));
    }

    #[test]
    fn step_wrap() {
        assert_eq!(step(0, -1, 3, true), Some(2));
        assert_eq!(step(2, 1, 3, true), Some(0));
        assert_eq!(step(1, 1, 1, true), Some(0));
    }

    #[test]
    fn skip_and_exhaust() {
        // Simulate navigation over 4 images where 2 and 3 are bad.
        let bad = [1usize, 2usize];
        let len = 4;
        let mut cur = 0usize;
        let mut attempts = 0usize;
        let mut found = None;
        while attempts < len {
            let next = step(cur, 1, len, false).unwrap();
            cur = next;
            attempts += 1;
            if !bad.contains(&next) {
                found = Some(next);
                break;
            }
        }
        assert_eq!(found, Some(3));

        // All bad: terminates after len attempts.
        let all_bad = [0usize, 1, 2];
        let mut attempts = 0usize;
        let mut cur = 0usize;
        let mut found = None;
        while attempts < 3 {
            let next = match step(cur, 1, 3, true) {
                Some(i) => i,
                None => break,
            };
            cur = next;
            attempts += 1;
            if !all_bad.contains(&next) {
                found = Some(next);
                break;
            }
        }
        assert_eq!(found, None);
        assert_eq!(attempts, 3);
    }
}
