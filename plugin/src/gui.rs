//! The CLAP `gui` extension: Drumforge's crug interface in the host's window.
//!
//! The window is a baseview child of the host's window, rendered with egui's
//! OpenGL painter (see `editor/`). The interface is the same `drumforge::ui::App`
//! as the desktop app; only its [`Host`](drumforge::ui::Host) differs: pad hits
//! go to the plugin's audio thread through a ring buffer, the transport comes
//! from the host, and the settings window offers interface sizes instead of devices.

use super::{Instance, instance};
use crate::editor::{self, EguiWindow, EguiWindowSettings, GraphicsConfig};
use baseview::host::{Host as BvHost, HostCallbacks, HostMainThreadCaller};
use baseview::{HandlerError, Window, WindowSize};
use clap_sys::ext::gui::*;
use clap_sys::host::clap_host;
use clap_sys::plugin::clap_plugin;
use raw_window_handle::{HandleError, HasWindowHandle, RawWindowHandle, WindowHandle};
use soniclaw::core::MidiMessage;
use std::ffi::{CStr, c_char};
use std::panic::{AssertUnwindSafe, catch_unwind};
use drumforge::dsp::shared::Shared;
use drumforge::params::{PAD_NOTES, Params};
use drumforge::ui::{self, Host};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

/// Interface sizes offered in the settings window.
const ZOOMS: [(f32, &str); 5] = [
    (0.7, "70%"),
    (0.85, "85%"),
    (1.0, "100%"),
    (1.15, "115%"),
    (1.3, "130%"),
];

/// Last interface size chosen (shared by all instances in this process).
static ZOOM: AtomicU32 = AtomicU32::new(0x3F59_999A); // 0.85

fn zoom() -> f32 {
    f32::from_bits(ZOOM.load(Ordering::Relaxed)).clamp(0.5, 2.0)
}

#[derive(Default)]
pub struct GuiState {
    created: bool,
    scale: f64,
    window: Option<Window>,
}

/// Close the editor (plugin destroy).
pub(crate) fn destroy_editor(i: &Instance) {
    // SAFETY: main thread.
    unsafe {
        let g = &mut *i.gui.get();
        if let Some(w) = g.window.take() {
            w.close();
        }
        g.created = false;
    }
}

pub(crate) fn on_main_thread(i: &Instance) {
    // SAFETY: main thread.
    unsafe {
        if let Some(w) = (*i.gui.get()).window.as_ref() {
            w.host_main_thread_callback();
        }
    }
}

// ---------------------------------------------------------------------------
// The interface's view of the plugin
// ---------------------------------------------------------------------------

struct PluginHost {
    notes: Arc<Mutex<rtrb::Producer<MidiMessage>>>,
    sample_rate: Arc<AtomicU64>,
}

impl Host for PluginHost {
    fn hit(&mut self, pad: usize, velocity: f32) {
        if let (Some(note), Ok(mut tx)) = (PAD_NOTES.get(pad), self.notes.lock()) {
            let _ = tx.push(MidiMessage::NoteOn {
                channel: 9,
                note: *note,
                velocity: (velocity * 127.0).round().clamp(1.0, 127.0) as u8,
            });
        }
    }
    fn panic(&mut self) {
        if let Ok(mut tx) = self.notes.lock() {
            let _ = tx.push(MidiMessage::AllNotesOff);
        }
    }
    fn status(&self) -> String {
        format!(
            "Plugin · {:.0} Hz · the sequencer follows the host while it plays",
            f64::from_bits(self.sample_rate.load(Ordering::Relaxed))
        )
    }
    fn is_plugin(&self) -> bool {
        true
    }
    fn settings_ui(&mut self, ui: &mut egui::Ui) -> Option<String> {
        ui.label(egui::RichText::new("Drumforge plugin").strong());
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.label("Interface size");
            let now = zoom();
            for (z, name) in ZOOMS {
                if ui.selectable_label((now - z).abs() < 0.01, name).clicked() {
                    ZOOM.store(z.to_bits(), Ordering::Relaxed);
                    ui.ctx().set_zoom_factor(z);
                }
            }
        });
        ui.add_space(6.0);
        let mut msg = None;
        if ui.button("Panic (stop all hits)").clicked() {
            self.panic();
            msg = Some("Stopped all hits".to_string());
        }
        ui.add_space(4.0);
        ui.label(
            egui::RichText::new(
                "While the host plays, the sequencer follows its tempo and song position. \
                 When it is stopped, the play button previews patterns at the kit's own tempo.",
            )
            .weak(),
        );
        msg
    }
}

/// The egui app run by the editor window.
struct EditorApp {
    instance: usize,
    params: Arc<Params>,
    shared: Arc<Shared>,
    host: Option<PluginHost>,
    app: Option<ui::App>,
    snapshot: Vec<f32>,
}

// SAFETY: the window moves the app to its own thread once, before `build`;
// `ui::App` is created in `build` and used only on that thread afterwards. The
// `instance` address is only used for `request_flush`, which CLAP makes thread-safe,
// and the instance outlives the window (destroy closes the window first).
unsafe impl Send for EditorApp {}

impl editor::App for EditorApp {
    fn build(&mut self, ctx: egui::Context, _frame: &mut editor::Frame) -> Result<(), HandlerError> {
        ui::install_theme(&ctx);
        let Some(host) = self.host.take() else {
            return Ok(());
        };
        // `None`: keep the state the plugin already holds (its kit or a restored session)
        self.app = Some(ui::App::new(self.params.clone(), self.shared.clone(), Box::new(host), None));
        Ok(())
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut editor::Frame) {
        let Some(app) = self.app.as_mut() else { return };
        app.show(ui);
        // tell the host about edits so it can record automation / mark the project changed
        let mut changed = false;
        for (s, p) in self.snapshot.iter_mut().zip(&self.params.all) {
            let v = p.get();
            if v != *s {
                *s = v;
                changed = true;
            }
        }
        if changed {
            // SAFETY: see `unsafe impl Send`.
            unsafe { (*(self.instance as *const Instance)).request_flush() };
        }
    }
}

// ---------------------------------------------------------------------------
// baseview ↔ CLAP host plumbing
// ---------------------------------------------------------------------------

#[derive(Clone, Copy)]
struct GuiHost(usize);

impl GuiHost {
    fn host(&self) -> *const clap_host {
        self.0 as *const clap_host
    }
    /// # Safety
    /// The host pointer must be live (it is, for the plugin's lifetime).
    unsafe fn gui_ext(&self) -> Option<&clap_host_gui> {
        // SAFETY: host pointer valid; extension pointers are static in the host.
        unsafe {
            let host = self.host();
            let get = (*host).get_extension?;
            get(host, CLAP_EXT_GUI.as_ptr())
                .cast::<clap_host_gui>()
                .as_ref()
        }
    }
}

impl HostMainThreadCaller for GuiHost {
    fn call_main_thread(&mut self) {
        // SAFETY: request_callback is thread-safe per CLAP.
        unsafe {
            let host = self.host();
            if let Some(f) = (*host).request_callback {
                f(host);
            }
        }
    }
}

impl HostCallbacks for GuiHost {
    fn request_resize(&mut self, size: WindowSize) -> Result<(), HandlerError> {
        // SAFETY: main thread (window callbacks run there via on_main_thread).
        unsafe {
            if let Some(f) = self.gui_ext().and_then(|g| g.request_resize)
                && f(self.host(), size.physical.width, size.physical.height)
            {
                return Ok(());
            }
        }
        Err(std::io::Error::other("host declined the resize").into())
    }
    fn destroyed(&mut self) {
        // SAFETY: as above.
        unsafe {
            if let Some(f) = self.gui_ext().and_then(|g| g.closed) {
                f(self.host(), true);
            }
        }
    }
}

struct Parent(RawWindowHandle);
impl HasWindowHandle for Parent {
    fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
        // SAFETY: CLAP keeps the parent alive until gui destroy / reparent.
        Ok(unsafe { WindowHandle::borrow_raw(self.0) })
    }
}

fn api() -> &'static CStr {
    #[cfg(target_os = "linux")]
    {
        CLAP_WINDOW_API_X11
    }
    #[cfg(target_os = "windows")]
    {
        CLAP_WINDOW_API_WIN32
    }
    #[cfg(target_os = "macos")]
    {
        CLAP_WINDOW_API_COCOA
    }
}

unsafe extern "C" fn is_api_supported(
    _: *const clap_plugin,
    a: *const c_char,
    floating: bool,
) -> bool {
    // SAFETY: host-owned C string.
    !floating && !a.is_null() && unsafe { CStr::from_ptr(a) } == api()
}

unsafe extern "C" fn get_preferred_api(
    _: *const clap_plugin,
    a: *mut *const c_char,
    floating: *mut bool,
) -> bool {
    // SAFETY: writable host pointers.
    unsafe {
        let (Some(a), Some(f)) = (a.as_mut(), floating.as_mut()) else {
            return false;
        };
        *a = api().as_ptr();
        *f = false;
        true
    }
}

unsafe extern "C" fn create(p: *const clap_plugin, a: *const c_char, floating: bool) -> bool {
    // SAFETY: main thread.
    unsafe {
        if !is_api_supported(p, a, floating) {
            return false;
        }
        let Some(i) = instance(p) else { return false };
        let g = &mut *i.gui.get();
        if g.created {
            return false;
        }
        g.created = true;
        if g.scale <= 0.0 {
            g.scale = 1.0;
        }
        true
    }
}

unsafe extern "C" fn destroy(p: *const clap_plugin) {
    // SAFETY: main thread.
    unsafe {
        if let Some(i) = instance(p) {
            let _ = catch_unwind(AssertUnwindSafe(|| destroy_editor(i)));
        }
    }
}

unsafe extern "C" fn set_scale(p: *const clap_plugin, scale: f64) -> bool {
    // SAFETY: main thread.
    unsafe {
        let Some(i) = instance(p) else { return false };
        if !scale.is_finite() || !(0.5..=4.0).contains(&scale) {
            return false;
        }
        (*i.gui.get()).scale = scale;
        true
    }
}

unsafe extern "C" fn get_size(p: *const clap_plugin, w: *mut u32, h: *mut u32) -> bool {
    // SAFETY: main thread; writable host pointers.
    unsafe {
        let (Some(i), Some(w), Some(h)) = (instance(p), w.as_mut(), h.as_mut()) else {
            return false;
        };
        let g = &*i.gui.get();
        if !g.created {
            return false;
        }
        if let Some(win) = g.window.as_ref() {
            let s = win.size().physical;
            (*w, *h) = (s.width, s.height);
        } else {
            let k = zoom() as f64 * g.scale.max(1.0);
            (*w, *h) = (
                (ui::WIDTH as f64 * k).round() as u32,
                (ui::HEIGHT as f64 * k).round() as u32,
            );
        }
        true
    }
}

unsafe extern "C" fn can_resize(_: *const clap_plugin) -> bool {
    // the layout is fixed; size changes come from the Interface size setting
    false
}

unsafe extern "C" fn get_resize_hints(
    _: *const clap_plugin,
    _: *mut clap_gui_resize_hints,
) -> bool {
    false
}

unsafe extern "C" fn adjust_size(p: *const clap_plugin, w: *mut u32, h: *mut u32) -> bool {
    // SAFETY: as get_size.
    unsafe { get_size(p, w, h) }
}

unsafe extern "C" fn set_size(p: *const clap_plugin, w: u32, h: u32) -> bool {
    // accept only our own size (hosts confirm sizes we requested)
    let (mut cw, mut ch) = (0, 0);
    // SAFETY: as get_size.
    unsafe { get_size(p, &mut cw, &mut ch) && cw == w && ch == h }
}

unsafe extern "C" fn set_parent(p: *const clap_plugin, window: *const clap_window) -> bool {
    // SAFETY: main thread; window is a host-owned handle valid until destroy.
    unsafe {
        catch_unwind(AssertUnwindSafe(|| {
            let (Some(i), Some(w)) = (instance(p), window.as_ref()) else {
                return false;
            };
            if !is_api_supported(p, w.api, false) || !(*i.gui.get()).created {
                return false;
            }
            #[cfg(target_os = "linux")]
            let raw = {
                if w.specific.x11 == 0 {
                    return false;
                }
                RawWindowHandle::Xlib(raw_window_handle::XlibWindowHandle::new(w.specific.x11))
            };
            #[cfg(target_os = "windows")]
            let raw = {
                let Some(hwnd) = std::num::NonZeroIsize::new(w.specific.win32 as isize) else {
                    return false;
                };
                RawWindowHandle::Win32(raw_window_handle::Win32WindowHandle::new(hwnd))
            };
            #[cfg(target_os = "macos")]
            let raw = {
                let Some(view) = std::ptr::NonNull::new(w.specific.cocoa) else {
                    return false;
                };
                RawWindowHandle::AppKit(raw_window_handle::AppKitWindowHandle::new(view))
            };
            let parent = Parent(raw);
            let g = &mut *i.gui.get();
            if let Some(win) = g.window.as_ref() {
                return win.set_parent(&parent).is_ok();
            }
            let host = PluginHost {
                notes: i.notes_tx.clone(),
                sample_rate: i.sample_rate.clone(),
            };
            let app = EditorApp {
                instance: i as *const Instance as usize,
                params: i.params.clone(),
                shared: i.shared.clone(),
                host: Some(host),
                app: None,
                snapshot: i.params.all.iter().map(|p| p.get()).collect(),
            };
            let graphics = GraphicsConfig {
                gl_config: baseview::gl::GlConfig {
                    alpha_bits: 0,
                    depth_bits: 0,
                    stencil_bits: 0,
                    srgb: false,
                    ..Default::default()
                },
                ..Default::default()
            };
            let settings = EguiWindowSettings::new()
                .with_title("Drumforge")
                .with_size(baseview::dpi::LogicalSize::new(
                    ui::WIDTH as f64,
                    ui::HEIGHT as f64,
                ))
                .with_zoom_factor(zoom())
                .with_resizable(false)
                .with_graphics_config(graphics)
                .with_parent(&parent);
            let gh = GuiHost(i.host as usize);
            let bv = BvHost::new().with_main_thread(gh).with_callbacks(gh);
            match EguiWindow::create_with_host(settings, app, Some(bv)) {
                Ok(win) => {
                    g.window = Some(win);
                    true
                }
                Err(e) => {
                    eprintln!("Drumforge: couldn't open the editor: {e}");
                    false
                }
            }
        }))
        .unwrap_or(false)
    }
}

unsafe extern "C" fn set_transient(_: *const clap_plugin, _: *const clap_window) -> bool {
    false
}

unsafe extern "C" fn suggest_title(_: *const clap_plugin, _: *const c_char) {}

unsafe extern "C" fn show(p: *const clap_plugin) -> bool {
    // SAFETY: main thread.
    unsafe {
        instance(p)
            .and_then(|i| (*i.gui.get()).window.as_ref())
            .is_some_and(|w| w.show().is_ok())
    }
}

unsafe extern "C" fn hide(p: *const clap_plugin) -> bool {
    // SAFETY: main thread.
    unsafe {
        instance(p)
            .and_then(|i| (*i.gui.get()).window.as_ref())
            .is_some_and(|w| w.hide().is_ok())
    }
}

pub(crate) static GUI: clap_plugin_gui = clap_plugin_gui {
    is_api_supported: Some(is_api_supported),
    get_preferred_api: Some(get_preferred_api),
    create: Some(create),
    destroy: Some(destroy),
    set_scale: Some(set_scale),
    get_size: Some(get_size),
    can_resize: Some(can_resize),
    get_resize_hints: Some(get_resize_hints),
    adjust_size: Some(adjust_size),
    set_size: Some(set_size),
    set_parent: Some(set_parent),
    set_transient: Some(set_transient),
    suggest_title: Some(suggest_title),
    show: Some(show),
    hide: Some(hide),
};
