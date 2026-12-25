//! The mpv engine (libmpv), loaded when the app starts, and a player built on it.
//!
//! Only the few functions the app needs are declared here, from mpv's `client.h`,
//! `render.h` and `render_gl.h` (client API 2.x). Everything the player asks for is
//! asynchronous, so a slow network drive never freezes the window.

use std::ffi::{CStr, CString, c_char, c_int, c_ulong, c_void};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use eframe::egui;
use eframe::glow::{self, HasContext};
use serde_json::Value;

type Handle = *mut c_void;
type Render = *mut c_void;

#[repr(C)]
struct RawEvent {
    id: c_int,
    error: c_int,
    userdata: u64,
    data: *mut c_void,
}

#[repr(C)]
struct EndFile {
    reason: c_int,
    error: c_int,
}

#[repr(C)]
struct RawProperty {
    name: *const c_char,
    format: c_int,
    data: *mut c_void,
}

#[repr(C)]
struct Param {
    kind: c_int,
    data: *mut c_void,
}

#[repr(C)]
struct GlInit {
    get_proc_address: unsafe extern "C" fn(*mut c_void, *const c_char) -> *mut c_void,
    context: *mut c_void,
}

#[repr(C)]
struct GlFbo {
    fbo: c_int,
    width: c_int,
    height: c_int,
    format: c_int,
}

const FORMAT_STRING: c_int = 1;
const FORMAT_FLAG: c_int = 3;
const FORMAT_DOUBLE: c_int = 5;

const EVENT_NONE: c_int = 0;
const EVENT_SHUTDOWN: c_int = 1;
const EVENT_COMMAND_REPLY: c_int = 5;
const EVENT_END_FILE: c_int = 7;
const EVENT_FILE_LOADED: c_int = 8;
const EVENT_PLAYBACK_RESTART: c_int = 21;
const EVENT_PROPERTY_CHANGE: c_int = 22;

const END_FILE_ERROR: c_int = 4;

/// `userdata` of seeks, so that a failed one is noticed.
const SEEK: u64 = 1;

macro_rules! library {
    ($($name:ident: fn($($arg:ty),*) $(-> $ret:ty)?;)*) => {
        /// The functions of libmpv.
        pub struct Lib {
            $($name: unsafe extern "C" fn($($arg),*) $(-> $ret)?,)*
            /// Kept, because the functions are only valid while it's loaded.
            _library: libloading::Library,
        }
        impl Lib {
            unsafe fn bind(library: libloading::Library) -> Result<Self, libloading::Error> {
                Ok(Self {
                    $($name: unsafe { *library.get(concat!(stringify!($name), "\0").as_bytes())? },)*
                    _library: library,
                })
            }
        }
    };
}

library! {
    mpv_client_api_version: fn() -> c_ulong;
    mpv_create: fn() -> Handle;
    mpv_initialize: fn(Handle) -> c_int;
    mpv_terminate_destroy: fn(Handle);
    mpv_set_option_string: fn(Handle, *const c_char, *const c_char) -> c_int;
    mpv_command_async: fn(Handle, u64, *const *const c_char) -> c_int;
    mpv_observe_property: fn(Handle, u64, *const c_char, c_int) -> c_int;
    mpv_wait_event: fn(Handle, f64) -> *mut RawEvent;
    mpv_set_wakeup_callback: fn(Handle, Option<unsafe extern "C" fn(*mut c_void)>, *mut c_void);
    mpv_error_string: fn(c_int) -> *const c_char;
    mpv_render_context_create: fn(*mut Render, Handle, *mut Param) -> c_int;
    mpv_render_context_set_update_callback: fn(Render, Option<unsafe extern "C" fn(*mut c_void)>, *mut c_void);
    mpv_render_context_update: fn(Render) -> u64;
    mpv_render_context_render: fn(Render, *mut Param) -> c_int;
    mpv_render_context_free: fn(Render);
}

#[cfg(windows)]
pub const FILE_NAME: &str = "libmpv-2.dll";
#[cfg(not(windows))]
pub const FILE_NAME: &str = "libmpv.so.2";

impl Lib {
    /// Looks next to the program, then in the folders above it, so that a build in
    /// `target\release` finds the file in the project's folder.
    pub fn load() -> Result<Arc<Self>, String> {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let mut places: Vec<PathBuf> = exe.ancestors().skip(1).take(4).map(|dir| dir.join(FILE_NAME)).collect();
        places.retain(|p| p.is_file());
        if cfg!(not(windows)) {
            places.push(FILE_NAME.into()); // the system's own copy
        }
        let mut problem = format!("{FILE_NAME} wasn't found next to the program.");
        for place in places {
            // Always a full path on Windows, so that no other folder is searched.
            match unsafe { libloading::Library::new(&place).and_then(|l| Lib::bind(l)) } {
                Ok(lib) => {
                    let major = unsafe { (lib.mpv_client_api_version)() } >> 16;
                    if major == 2 {
                        return Ok(Arc::new(lib));
                    }
                    problem = format!("{} is version {major} of the engine, but version 2 is needed.", place.display());
                }
                Err(e) => problem = format!("{} can't be used: {e}", place.display()),
            }
        }
        Err(problem)
    }

    fn error(&self, code: c_int) -> String {
        unsafe { CStr::from_ptr((self.mpv_error_string)(code)) }.to_string_lossy().into_owned()
    }
}

/// One mpv, which plays one file.
struct Core {
    lib: Arc<Lib>,
    handle: Handle,
}

// mpv's functions may be called from any thread.
unsafe impl Send for Core {}

impl Core {
    fn new(lib: &Arc<Lib>, options: &[(&str, &str)]) -> Result<Self, String> {
        let handle = unsafe { (lib.mpv_create)() };
        if handle.is_null() {
            return Err("The mpv engine didn't start.".into());
        }
        let core = Self { lib: lib.clone(), handle };
        // Nothing from the user's own mpv settings, no scripts, and no internet addresses.
        let common = [
            ("config", "no"),
            ("load-scripts", "no"),
            ("load-stats-overlay", "no"),
            ("load-osd-console", "no"),
            ("load-auto-profiles", "no"),
            ("ytdl", "no"),
            ("osc", "no"),
            ("terminal", "no"),
        ];
        for (name, value) in common.iter().chain(options) {
            let (n, v) = (cstring(name), cstring(value));
            // An option this version of mpv doesn't have is not worth failing for.
            unsafe { (lib.mpv_set_option_string)(handle, n.as_ptr(), v.as_ptr()) };
        }
        // For trying the app out on a computer without a sound card.
        #[cfg(debug_assertions)]
        if std::env::var_os("MOBE_MATCH_SILENT").is_some() && !options.iter().any(|o| o.0 == "ao") {
            unsafe { (lib.mpv_set_option_string)(handle, c"ao".as_ptr(), c"null".as_ptr()) };
        }
        #[cfg(debug_assertions)]
        if let Ok(folder) = std::env::var("MOBE_MATCH_LOGS") {
            let file = format!("{folder}/{handle:p}-{}.log", options[1].1);
            let (n, v) = (cstring("log-file"), cstring(&file));
            unsafe { (lib.mpv_set_option_string)(handle, n.as_ptr(), v.as_ptr()) };
        }
        match unsafe { (lib.mpv_initialize)(handle) } {
            code if code < 0 => Err(lib.error(code)),
            _ => Ok(core),
        }
    }

    fn command(&self, id: u64, args: &[&str]) {
        let args: Vec<CString> = args.iter().map(|a| cstring(a)).collect();
        let mut pointers: Vec<*const c_char> = args.iter().map(|a| a.as_ptr()).collect();
        pointers.push(std::ptr::null());
        unsafe { (self.lib.mpv_command_async)(self.handle, id, pointers.as_ptr()) };
    }

    fn set(&self, name: &str, value: &str) {
        self.command(0, &["set", name, value]);
    }

    fn observe(&self, name: &str, format: c_int) {
        let name = cstring(name);
        unsafe { (self.lib.mpv_observe_property)(self.handle, 0, name.as_ptr(), format) };
    }

    /// Waits up to `seconds` for something to happen.
    fn event(&self, seconds: f64) -> Event {
        unsafe {
            let raw = &*(self.lib.mpv_wait_event)(self.handle, seconds);
            match raw.id {
                EVENT_NONE => Event::Nothing,
                EVENT_SHUTDOWN => Event::Ended(None),
                EVENT_END_FILE => {
                    let end = &*(raw.data as *const EndFile);
                    Event::Ended((end.reason == END_FILE_ERROR).then(|| self.lib.error(end.error)))
                }
                EVENT_FILE_LOADED => Event::Loaded,
                EVENT_PLAYBACK_RESTART => Event::Restarted,
                EVENT_COMMAND_REPLY if raw.error < 0 && raw.userdata == SEEK => Event::SeekFailed,
                EVENT_PROPERTY_CHANGE => {
                    let property = &*(raw.data as *const RawProperty);
                    let name = CStr::from_ptr(property.name).to_string_lossy().into_owned();
                    let value = match property.format {
                        FORMAT_STRING => Value::String(
                            CStr::from_ptr(*(property.data as *const *const c_char)).to_string_lossy().into(),
                        ),
                        FORMAT_FLAG => Value::Bool(*(property.data as *const c_int) != 0),
                        FORMAT_DOUBLE => Value::from(*(property.data as *const f64)),
                        _ => Value::Null,
                    };
                    Event::Property(name, value)
                }
                _ => Event::Other,
            }
        }
    }
}

impl Drop for Core {
    fn drop(&mut self) {
        unsafe { (self.lib.mpv_terminate_destroy)(self.handle) };
    }
}

enum Event {
    Nothing,
    Other,
    Loaded,
    /// Playback goes on after loading or a seek.
    Restarted,
    SeekFailed,
    /// With what went wrong, if something did.
    Ended(Option<String>),
    Property(String, Value),
}

fn cstring(text: &str) -> CString {
    CString::new(text.replace('\0', "")).unwrap()
}

// ----- drawing -----

type GetProcAddress = Arc<dyn Fn(&CStr) -> *const c_void + Send + Sync>;

/// What a player needs from the window it draws in.
#[derive(Clone)]
pub struct Screen {
    pub gl: Arc<glow::Context>,
    pub get_proc_address: GetProcAddress,
    pub ctx: egui::Context,
}

unsafe extern "C" fn proc_address(context: *mut c_void, name: *const c_char) -> *mut c_void {
    unsafe { (*(context as *const GetProcAddress))(CStr::from_ptr(name)) as *mut c_void }
}

/// Called by mpv, on its own threads, when there is something new to look at.
unsafe extern "C" fn wake(ctx: *mut c_void) {
    unsafe { &*(ctx as *const egui::Context) }.request_repaint();
}

/// Puts OpenGL back the way it is at the start. mpv expects that, and egui leaves it otherwise.
fn clean(gl: &glow::Context) {
    unsafe {
        for setting in [
            glow::SCISSOR_TEST,
            glow::BLEND,
            glow::CULL_FACE,
            glow::DEPTH_TEST,
            glow::STENCIL_TEST,
            glow::FRAMEBUFFER_SRGB,
        ] {
            gl.disable(setting);
        }
        gl.color_mask(true, true, true, true);
        gl.use_program(None);
        gl.bind_vertex_array(None);
        for buffer in [glow::ARRAY_BUFFER, glow::PIXEL_UNPACK_BUFFER, glow::PIXEL_PACK_BUFFER] {
            gl.bind_buffer(buffer, None);
        }
        for (setting, value) in [
            (glow::UNPACK_ALIGNMENT, 4),
            (glow::UNPACK_ROW_LENGTH, 0),
            (glow::UNPACK_SKIP_ROWS, 0),
            (glow::UNPACK_SKIP_PIXELS, 0),
        ] {
            gl.pixel_store_i32(setting, value);
        }
        gl.active_texture(glow::TEXTURE0);
        gl.bind_texture(glow::TEXTURE_2D, None);
        gl.bind_framebuffer(glow::FRAMEBUFFER, None);
    }
}

/// A texture that mpv draws in.
pub struct Target {
    gl: Arc<glow::Context>,
    fbo: glow::Framebuffer,
    pub texture: glow::Texture,
    pub size: [u32; 2],
}

impl Target {
    pub fn new(gl: &Arc<glow::Context>, size: [u32; 2]) -> Result<Self, String> {
        unsafe {
            let texture = gl.create_texture()?;
            let fbo = gl.create_framebuffer()?;
            let mut target = Self { gl: gl.clone(), fbo, texture, size: [0, 0] };
            target.resize(size);
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fbo));
            gl.framebuffer_texture_2d(glow::FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::TEXTURE_2D, Some(texture), 0);
            gl.bind_framebuffer(glow::FRAMEBUFFER, None);
            Ok(target)
        }
    }

    pub fn resize(&mut self, size: [u32; 2]) {
        let size = size.map(|s| s.clamp(16, 4096));
        if size == self.size {
            return;
        }
        self.size = size;
        let gl = &self.gl;
        unsafe {
            gl.bind_texture(glow::TEXTURE_2D, Some(self.texture));
            for (name, value) in [
                (glow::TEXTURE_MIN_FILTER, glow::LINEAR_MIPMAP_LINEAR),
                (glow::TEXTURE_MAG_FILTER, glow::LINEAR),
                (glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE),
                (glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE),
            ] {
                gl.tex_parameter_i32(glow::TEXTURE_2D, name, value as i32);
            }
            gl.tex_image_2d(
                glow::TEXTURE_2D,
                0,
                glow::RGBA8 as i32,
                size[0] as i32,
                size[1] as i32,
                0,
                glow::RGBA,
                glow::UNSIGNED_BYTE,
                glow::PixelUnpackData::Slice(None),
            );
            gl.generate_mipmap(glow::TEXTURE_2D);
            gl.bind_texture(glow::TEXTURE_2D, None);
        }
    }

    /// The picture as it is now, half as large.
    fn read_small(&self) -> image::RgbaImage {
        image::imageops::thumbnail(&self.read(), self.size[0] / 2, self.size[1] / 2)
    }

    /// The picture as it is now.
    fn read(&self) -> image::RgbaImage {
        let [w, h] = self.size;
        let mut pixels = vec![0u8; (w * h * 4) as usize];
        unsafe {
            self.gl.bind_framebuffer(glow::FRAMEBUFFER, Some(self.fbo));
            self.gl.pixel_store_i32(glow::PACK_ALIGNMENT, 1);
            self.gl.pixel_store_i32(glow::PACK_ROW_LENGTH, 0);
            self.gl.bind_buffer(glow::PIXEL_PACK_BUFFER, None);
            self.gl.read_pixels(
                0,
                0,
                w as i32,
                h as i32,
                glow::RGBA,
                glow::UNSIGNED_BYTE,
                glow::PixelPackData::Slice(Some(&mut pixels)),
            );
            self.gl.bind_framebuffer(glow::FRAMEBUFFER, None);
        }
        for p in pixels.chunks_exact_mut(4) {
            p[3] = 255;
        }
        image::RgbaImage::from_raw(w, h, pixels).expect("the size matches")
    }

    /// Frees the framebuffer. The texture is only freed when `texture_too`: one that egui
    /// shows belongs to egui.
    pub fn free(self, texture_too: bool) {
        unsafe {
            self.gl.delete_framebuffer(self.fbo);
            if texture_too {
                self.gl.delete_texture(self.texture);
            }
        }
    }
}

// ----- the player -----

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Track {
    pub id: i64,
    /// `video`, `audio` or `sub`.
    pub kind: String,
    pub lang: String,
    pub title: String,
    pub codec: String,
    pub channels: i64,
    pub external: bool,
    pub forced: bool,
    pub default: bool,
    /// A cover picture rather than a real video.
    pub cover: bool,
    pub size: [i64; 2],
}

fn tracks(json: &str) -> Vec<Track> {
    let list: Vec<Value> = serde_json::from_str(json).unwrap_or_default();
    let text = |t: &Value, key: &str| t[key].as_str().unwrap_or_default().to_owned();
    let flag = |t: &Value, key: &str| t[key].as_bool().unwrap_or(false);
    list.iter()
        .map(|t| Track {
            id: t["id"].as_i64().unwrap_or(0),
            kind: text(t, "type"),
            lang: text(t, "lang"),
            title: text(t, "title"),
            codec: text(t, "codec"),
            channels: t["demux-channel-count"].as_i64().unwrap_or(0),
            external: flag(t, "external"),
            forced: flag(t, "forced"),
            default: flag(t, "default"),
            cover: flag(t, "albumart") || flag(t, "image"),
            size: [t["demux-w"].as_i64().unwrap_or(0), t["demux-h"].as_i64().unwrap_or(0)],
        })
        .collect()
}

#[derive(Clone, Copy, PartialEq)]
pub enum Use {
    /// Shown in the window, with sound and subtitles.
    Watch,
    /// Takes still pictures in the background.
    Stills,
}

/// What is known about the file so far.
#[derive(Clone, Default)]
pub struct State {
    /// The first picture is there.
    pub ready: bool,
    pub error: Option<String>,
    pub duration: f64,
    pub time: f64,
    pub at_end: bool,
    /// Brighter than a normal picture (HDR).
    pub hdr: bool,
    pub tracks: Vec<Track>,
}

impl State {
    pub fn has_video(&self) -> bool {
        self.tracks.iter().any(|t| t.kind == "video" && !t.cover)
    }
}

pub struct Player {
    // Dropped by hand, in the right order.
    render: Render,
    core: std::mem::ManuallyDrop<Core>,
    screen: *mut GetProcAddress,
    wake_ctx: *mut egui::Context,
    pub state: State,
    /// Where to go next, and whether exactly there or to the nearest keyframe (faster).
    wanted: Option<(f64, bool)>,
    /// When the seek under way was asked for.
    seeking: Option<Instant>,
    /// A new picture came since the last seek was asked for.
    pub new_picture: bool,
    redraw: bool,
}

impl Player {
    pub fn new(lib: &Arc<Lib>, screen: &Screen, path: &Path, purpose: Use) -> Result<Self, String> {
        let mut options = vec![
            ("vo", "libmpv"),
            ("pause", "yes"),
            ("keep-open", "yes"),
            // Decoding on the graphics card when that's possible, copied back so that it
            // works with any driver.
            ("hwdec", "auto-copy-safe"),
            ("osd-level", "0"),
            // The better scalers use tables that some versions of mpv leave partly unset, which
            // shows as black lines or a black picture. Drawing twice as large and shrinking the
            // result (see `Target`) looks as good at these sizes.
            ("scale", "bilinear"),
            ("dscale", "bilinear"),
            ("cscale", "bilinear"),
            // Leaves nothing behind on the disk.
            ("gpu-shader-cache", "no"),
            ("icc-cache", "no"),
            ("audio-display", "no"),
            // While paused, there's no need to read far ahead over the network.
            ("demuxer-max-bytes", "48MiB"),
            ("demuxer-max-back-bytes", "16MiB"),
        ];
        match purpose {
            Use::Watch => options.extend([
                ("mute", "yes"),
                ("audio-fallback-to-null", "yes"),
                ("audio-client-name", "MoBe Match"),
                // Subtitle files named like the video, also with a language: "Name.en.srt".
                ("sub-auto", "exact"),
                ("sub-file-paths", "subs:Subs:subtitles:Subtitles"),
                ("sub-visibility", "no"),
                ("sub-scale", "1.6"),
            ]),
            Use::Stills => {
                options.extend([("aid", "no"), ("sid", "no"), ("sub-auto", "no"), ("audio-file-auto", "no")])
            }
        }
        let core = Core::new(lib, &options)?;
        // From here on, `drop` cleans up.
        let mut player = Self {
            render: std::ptr::null_mut(),
            core: std::mem::ManuallyDrop::new(core),
            screen: Box::into_raw(Box::new(screen.get_proc_address.clone())),
            wake_ctx: Box::into_raw(Box::new(screen.ctx.clone())),
            state: State::default(),
            wanted: None,
            seeking: None,
            new_picture: false,
            redraw: false,
        };
        clean(&screen.gl);
        unsafe {
            let mut init = GlInit { get_proc_address: proc_address, context: player.screen.cast() };
            let mut params = [
                Param { kind: 1, data: c"opengl".as_ptr() as *mut c_void },
                Param { kind: 2, data: (&raw mut init).cast() },
                Param { kind: 0, data: std::ptr::null_mut() },
            ];
            let code = (lib.mpv_render_context_create)(&raw mut player.render, player.core.handle, params.as_mut_ptr());
            if code < 0 {
                return Err(format!("The graphics card can't be used: {}", lib.error(code)));
            }
            (lib.mpv_render_context_set_update_callback)(player.render, Some(wake), player.wake_ctx.cast());
            (lib.mpv_set_wakeup_callback)(player.core.handle, Some(wake), player.wake_ctx.cast());
        }
        for (name, format) in [
            ("time-pos", FORMAT_DOUBLE),
            ("duration", FORMAT_DOUBLE),
            ("eof-reached", FORMAT_FLAG),
            ("track-list", FORMAT_STRING),
            ("video-params/gamma", FORMAT_STRING),
        ] {
            player.core.observe(name, format);
        }
        let path = path.to_str().ok_or("The file's name has characters that can't be read.")?;
        player.core.command(0, &["loadfile", path]);
        Ok(player)
    }

    /// Takes in what happened since the last time.
    pub fn poll(&mut self) {
        loop {
            match self.core.event(0.0) {
                Event::Nothing => break,
                Event::Other | Event::Loaded => {}
                Event::Restarted => {
                    self.state.ready = true;
                    self.seeking = None;
                    // When the window was too slow to fetch the picture, mpv doesn't announce it again.
                    self.redraw = true;
                }
                Event::SeekFailed => self.seeking = None,
                Event::Ended(error) => {
                    if self.state.error.is_none() {
                        self.state.error = Some(error.unwrap_or_else(|| "the file was closed".into()));
                    }
                    break;
                }
                Event::Property(name, value) => match name.as_str() {
                    "time-pos" => self.state.time = value.as_f64().unwrap_or(self.state.time),
                    "duration" => self.state.duration = value.as_f64().unwrap_or(0.0),
                    "eof-reached" => self.state.at_end = value.as_bool().unwrap_or(false),
                    "track-list" => self.state.tracks = tracks(value.as_str().unwrap_or("[]")),
                    "video-params/gamma" => self.state.hdr = matches!(value.as_str(), Some("pq" | "hlg")),
                    _ => {}
                },
            }
        }
        // A seek that never reports back must not block the next one.
        if self.seeking.is_some_and(|since| since.elapsed() > Duration::from_secs(20)) {
            self.seeking = None;
        }
        if self.state.ready
            && self.seeking.is_none()
            && let Some((time, exact)) = self.wanted.take()
        {
            self.new_picture = false;
            self.seeking = Some(Instant::now());
            let how = if exact { "absolute+exact" } else { "absolute+keyframes" };
            self.core.command(SEEK, &["seek", &format!("{time:.4}"), how]);
        }
    }

    /// Goes to a time. While a seek is under way only the last request is kept.
    pub fn seek(&mut self, time: f64, exact: bool) {
        let last = if self.state.duration > 0.5 { self.state.duration - 0.2 } else { f64::MAX };
        self.wanted = Some((time.clamp(0.0, last), exact));
    }

    pub fn busy(&self) -> bool {
        !self.state.ready || self.seeking.is_some() || self.wanted.is_some()
    }

    pub fn set_paused(&self, paused: bool) {
        self.core.set("pause", if paused { "yes" } else { "no" });
    }

    pub fn set_muted(&self, muted: bool) {
        self.core.set("mute", if muted { "yes" } else { "no" });
    }

    pub fn show_subtitles(&self, show: bool) {
        self.core.set("sub-visibility", if show { "yes" } else { "no" });
    }

    /// Picks a track (`aid` or `sid`); `None` for no track.
    pub fn choose(&self, which: &str, id: Option<i64>) {
        self.core.set(which, &id.map_or("no".to_owned(), |id| id.to_string()));
    }

    pub fn add_subtitles(&self, path: &Path) {
        if let Some(path) = path.to_str() {
            self.core.command(0, &["sub-add", path, "select"]);
        }
    }

    /// Draws the picture if there is a new one, or if `again` (the size changed, say).
    pub fn draw(&mut self, target: &Target, again: bool) {
        const NEW_FRAME: u64 = 1;
        let new = unsafe { (self.core.lib.mpv_render_context_update)(self.render) } & NEW_FRAME != 0;
        if !new && !again && !std::mem::take(&mut self.redraw) {
            return;
        }
        self.redraw = false;
        self.new_picture |= new;
        let gl = &target.gl;
        unsafe {
            clean(gl);
            let mut fbo = GlFbo {
                fbo: target.fbo.0.get() as c_int,
                width: target.size[0] as c_int,
                height: target.size[1] as c_int,
                format: glow::RGBA8 as c_int,
            };
            let (mut flip, mut wait): (c_int, c_int) = (0, 0);
            let mut params = [
                Param { kind: 3, data: (&raw mut fbo).cast() },
                Param { kind: 4, data: (&raw mut flip).cast() },
                Param { kind: 12, data: (&raw mut wait).cast() }, // don't wait for the frame's time
                Param { kind: 0, data: std::ptr::null_mut() },
            ];
            (self.core.lib.mpv_render_context_render)(self.render, params.as_mut_ptr());
            // The smaller copies that the graphics card uses to shrink the picture smoothly.
            gl.active_texture(glow::TEXTURE0);
            gl.bind_texture(glow::TEXTURE_2D, Some(target.texture));
            gl.generate_mipmap(glow::TEXTURE_2D);
            // And back again, because egui expects some of the same.
            clean(gl);
        }
    }
}

impl Drop for Player {
    /// Needs the window's OpenGL context, like everything that draws.
    fn drop(&mut self) {
        let lib = self.core.lib.clone();
        unsafe {
            (lib.mpv_set_wakeup_callback)(self.core.handle, None, std::ptr::null_mut());
            if !self.render.is_null() {
                (lib.mpv_render_context_set_update_callback)(self.render, None, std::ptr::null_mut());
                (lib.mpv_render_context_free)(self.render);
            }
            drop(Box::from_raw(self.wake_ctx));
            drop(Box::from_raw(self.screen));
        }
        // This closes the file. It can take a moment on a slow network, so not on this thread.
        let core = unsafe { std::mem::ManuallyDrop::take(&mut self.core) };
        std::thread::spawn(move || drop(core));
    }
}

// ----- still pictures -----

pub struct Still<T> {
    pub tag: T,
    pub time: f64,
    pub image: image::RgbaImage,
}

/// Takes still pictures from a file, one after the other, without disturbing what's shown.
pub struct Stills<T> {
    player: Player,
    target: Option<Target>,
    queue: std::collections::VecDeque<(T, f64, bool)>,
    current: Option<T>,
    /// Since when the player has been done with the current request.
    settled: Option<Instant>,
}

impl<T> Stills<T> {
    /// The pictures are half of `size`.
    pub fn new(lib: &Arc<Lib>, screen: &Screen, path: &Path, size: [u32; 2]) -> Result<Self, String> {
        let player = Player::new(lib, screen, path, Use::Stills)?;
        Ok(Self {
            player,
            target: Some(Target::new(&screen.gl, size)?),
            queue: Default::default(),
            current: None,
            settled: None,
        })
    }

    pub fn ask(&mut self, tag: T, time: f64, exact: bool) {
        self.queue.push_back((tag, time, exact));
    }

    /// Asks for pictures at these times before all the others that are waiting.
    pub fn ask_first(&mut self, requests: impl DoubleEndedIterator<Item = (T, f64)>) {
        for (tag, time) in requests.rev() {
            self.queue.push_front((tag, time, true));
        }
    }

    /// Forgets the requests that aren't wanted any more.
    pub fn forget(&mut self, unwanted: impl Fn(&T) -> bool) {
        self.queue.retain(|(tag, ..)| !unwanted(tag));
        if self.current.as_ref().is_some_and(&unwanted) {
            self.current = None;
        }
    }

    pub fn state(&self) -> &State {
        &self.player.state
    }

    pub fn failed(&self) -> bool {
        self.player.state.error.is_some()
    }

    pub fn working(&self) -> bool {
        !self.failed() && (self.current.is_some() || !self.queue.is_empty())
    }

    /// Returns a picture when one is ready.
    pub fn poll(&mut self) -> Option<Still<T>> {
        let target = self.target.as_ref()?;
        self.player.poll();
        self.player.draw(target, false);
        if self.player.busy() || self.player.state.error.is_some() {
            return None;
        }
        let mut done = None;
        // The picture can come a moment after the seek is reported done. If none comes, it's
        // the one already there.
        let late = self.settled.get_or_insert_with(Instant::now).elapsed() > Duration::from_millis(700);
        if self.current.is_some() && (self.player.new_picture || late) {
            self.player.draw(target, true);
            let tag = self.current.take()?;
            done = Some(Still { tag, time: self.player.state.time, image: target.read_small() });
        }
        if self.current.is_none()
            && let Some((tag, time, exact)) = self.queue.pop_front()
        {
            self.current = Some(tag);
            self.settled = None;
            self.player.seek(time, exact);
            self.player.poll();
        }
        done
    }
}

impl<T> Drop for Stills<T> {
    fn drop(&mut self) {
        if let Some(target) = self.target.take() {
            target.free(true);
        }
    }
}

// ----- sound -----

/// Removes sound files that were left behind because the app was closed during a comparison.
pub fn clean_up() {
    let old = |file: &std::fs::DirEntry| {
        let age = file.metadata().ok()?.modified().ok()?.elapsed().ok()?;
        Some(age > Duration::from_secs(3600))
    };
    for file in std::fs::read_dir(std::env::temp_dir()).into_iter().flatten().flatten() {
        let name = file.file_name();
        let name = name.to_string_lossy();
        if name.starts_with("mobe-match-") && name.ends_with(".pcm") && old(&file) == Some(true) {
            let _ = std::fs::remove_file(file.path());
        }
    }
}

/// Reads part of a file's sound as 8 kHz mono samples. Blocks until it's done, so it
/// belongs on a background thread.
pub fn read_sound(
    lib: &Arc<Lib>,
    path: &Path,
    track: i64,
    from: f64,
    seconds: f64,
    cancel: &AtomicBool,
) -> Result<Vec<f32>, String> {
    use std::sync::atomic::AtomicU64;
    static COUNT: AtomicU64 = AtomicU64::new(0);
    let name = format!("mobe-match-{}-{}.pcm", std::process::id(), COUNT.fetch_add(1, Ordering::Relaxed));
    let file = std::env::temp_dir().join(name);
    let result = (|| {
        let core = Core::new(
            lib,
            &[
                ("vid", "no"),
                ("sid", "no"),
                ("sub-auto", "no"),
                ("audio-file-auto", "no"),
                ("aid", &track.to_string()),
                ("ao", "pcm"),
                ("ao-pcm-waveheader", "no"),
                ("ao-pcm-file", file.to_str().ok_or("The temporary folder can't be used.")?),
                ("audio-format", "s16"),
                ("audio-samplerate", "8000"),
                ("audio-channels", "mono"),
                ("hr-seek", "yes"),
                ("start", &format!("{:.3}", from.max(0.0))),
                ("length", &format!("{seconds:.3}")),
            ],
        )?;
        core.command(0, &["loadfile", path.to_str().ok_or("The file's name can't be read.")?]);
        loop {
            if cancel.load(Ordering::Relaxed) {
                return Err("canceled".into());
            }
            match core.event(0.2) {
                Event::Ended(None) => return Ok(()),
                Event::Ended(Some(error)) => return Err(error),
                _ => {}
            }
        }
    })();
    // mpv has closed the file by now.
    let bytes = std::fs::read(&file);
    let _ = std::fs::remove_file(&file);
    result?;
    let bytes = bytes.map_err(|_| "The sound couldn't be read.".to_owned())?;
    Ok(bytes.chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]]) as f32 / 32768.0).collect())
}
