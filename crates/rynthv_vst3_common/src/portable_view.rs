use crate::session::PluginSession;
use egui_baseview::{
    EguiWindow, EguiWindowSettings, Frame,
    baseview::{HandlerError, Window, dpi::LogicalSize},
};
use raw_window_handle::{RawWindowHandle, WindowHandle};
use rynthvx::{
    app::App,
    eframe::egui,
    plugin::{
        DEFAULT_PLUGIN_WINDOW_HEIGHT, DEFAULT_PLUGIN_WINDOW_WIDTH, MIN_PLUGIN_WINDOW_HEIGHT,
        MIN_PLUGIN_WINDOW_WIDTH,
    },
    ui,
};
use std::{
    cell::{Cell, RefCell},
    ffi::c_void,
    sync::{
        Arc, Mutex,
        atomic::{AtomicPtr, Ordering},
    },
};
use vst3::{
    Class, ComPtr, ComRef, ComWrapper,
    Steinberg::{
        FIDString, IPlugFrame, IPlugFrameTrait, IPlugView, IPlugViewTrait, TBool, ViewRect, char16,
        int16, kInvalidArgument, kResultFalse, kResultOk, kResultTrue, tresult,
    },
};

#[cfg(target_os = "macos")]
const PLATFORM: &str = "NSView";
#[cfg(target_os = "linux")]
const PLATFORM: &str = "X11EmbedWindowID";

fn load_preferences() -> (ui::settings::Preferences, Option<String>) {
    match rynthvx::settings_store::path("preferences.json")
        .and_then(|path| ui::settings::Preferences::load(&path))
    {
        Ok(prefs) => (prefs, None),
        Err(err) => (ui::settings::Preferences::default(), Some(err)),
    }
}

#[derive(Default)]
struct ResizeBridge {
    frame: Mutex<Option<ComPtr<IPlugFrame>>>,
    view: AtomicPtr<IPlugView>,
}

struct Editor(Arc<PluginSession>, Arc<ResizeBridge>);
impl egui_baseview::App for Editor {
    fn build(&mut self, ctx: egui::Context, _: &mut Frame) -> Result<(), HandlerError> {
        let session = &self.0;
        let mut guard = session.shared_app.lock().unwrap_or_else(|e| e.into_inner());
        let project = session.take_headless_project();
        let path = session.host.external_project_path();
        let app = if let Some(app) = guard.app.as_mut() {
            app.reattach_gpu(&ctx, None);
            app
        } else {
            let (prefs, error) = load_preferences();
            let backend = prefs.graphics_backend;
            guard.app.insert(App::new_in_context(
                &ctx,
                None,
                session.host.clone(),
                path.clone(),
                prefs,
                error,
                backend,
            ))
        };
        if let Some(project) = project {
            app.apply_loaded_project(project, path, false);
        }
        session
            .host
            .set_repaint_hook(Some(Box::new(move || ctx.request_repaint())));
        session.view_attached.store(true, Ordering::Release);
        Ok(())
    }
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut Frame) {
        #[cfg(target_os = "macos")]
        let mut playing = false;
        if let Ok(mut guard) = self.0.shared_app.lock()
            && let Some(app) = guard.app.as_mut()
        {
            app.render_ui(ui);
            #[cfg(target_os = "macos")]
            {
                playing = app.editor.transport.playing;
            }
        }
        #[cfg(target_os = "macos")]
        if playing {
            _frame.baseview_window().request_redraw();
        }
        // The host can synchronously call onSize. Release UI and frame locks first.
        if let Some((width, height)) = self.0.host.take_window_resize() {
            let frame = self.1.frame.lock().ok().and_then(|slot| slot.clone());
            let view = self.1.view.load(Ordering::Acquire);
            if let Some(frame) = frame
                && !view.is_null()
            {
                let mut rect = ViewRect {
                    left: 0,
                    top: 0,
                    right: width as i32,
                    bottom: height as i32,
                };
                // The host owns the view until removal detaches the editor.
                unsafe { frame.resizeView(view, &mut rect) };
            }
        }
    }
}
impl Drop for Editor {
    fn drop(&mut self) {
        self.0.host.set_repaint_hook(None);
        if let Ok(mut guard) = self.0.shared_app.lock()
            && let Some(app) = guard.app.as_mut()
        {
            app.on_exit_cleanup();
            app.reattach_gpu(&egui::Context::default(), None);
        }
        self.0.view_attached.store(false, Ordering::Release);
    }
}

pub struct PluginPlugView {
    session: Arc<PluginSession>,
    resize: Arc<ResizeBridge>,
    window: RefCell<Option<Window>>,
    size: Cell<(i32, i32)>,
}
impl Class for PluginPlugView {
    type Interfaces = (IPlugView,);
}
impl PluginPlugView {
    pub fn new(session: Arc<PluginSession>) -> ComWrapper<Self> {
        let (w, h) = session.host.saved_state.read().map_or(
            (DEFAULT_PLUGIN_WINDOW_WIDTH, DEFAULT_PLUGIN_WINDOW_HEIGHT),
            |saved| saved.window_size(),
        );
        let wrapper = ComWrapper::new(Self {
            session,
            resize: Arc::default(),
            window: RefCell::new(None),
            size: Cell::new((w as i32, h as i32)),
        });
        if let Some(view) = wrapper.as_com_ref::<IPlugView>() {
            wrapper.resize.view.store(view.as_ptr(), Ordering::Release);
        }
        wrapper
    }
}
impl IPlugViewTrait for PluginPlugView {
    unsafe fn isPlatformTypeSupported(&self, kind: FIDString) -> tresult {
        if unsafe { crate::read_cstr(kind) } == PLATFORM {
            kResultTrue
        } else {
            kResultFalse
        }
    }
    unsafe fn attached(&self, parent: *mut c_void, kind: FIDString) -> tresult {
        if parent.is_null()
            || unsafe { self.isPlatformTypeSupported(kind) } != kResultTrue
            || self.window.borrow().is_some()
        {
            return kInvalidArgument;
        }
        #[cfg(target_os = "macos")]
        let raw = RawWindowHandle::AppKit(raw_window_handle::AppKitWindowHandle::new(
            std::ptr::NonNull::new(parent).unwrap(),
        ));
        #[cfg(target_os = "linux")]
        let raw = RawWindowHandle::Xlib(raw_window_handle::XlibWindowHandle::new(parent as _));
        // The host keeps the parent valid until removed().
        let handle = unsafe { WindowHandle::borrow_raw(raw) };
        let (w, h) = self.size.get();
        let settings = EguiWindowSettings::new()
            .with_parent(&handle)
            .with_size(LogicalSize::new(w as f32, h as f32));
        match EguiWindow::create(settings, Editor(self.session.clone(), self.resize.clone())) {
            Ok(window) => {
                // The X11 child must be mapped before the host can display it.
                #[cfg(target_os = "linux")]
                if window.show().is_err() {
                    window.close();
                    return kResultFalse;
                }
                self.window.replace(Some(window));
                kResultOk
            }
            Err(_) => kResultFalse,
        }
    }
    unsafe fn removed(&self) -> tresult {
        if let Some(window) = self.window.take() {
            window.close();
        }
        kResultOk
    }
    unsafe fn onWheel(&self, _: f32) -> tresult {
        kResultFalse
    }
    unsafe fn onKeyDown(&self, _: char16, _: int16, _: int16) -> tresult {
        kResultFalse
    }
    unsafe fn onKeyUp(&self, _: char16, _: int16, _: int16) -> tresult {
        kResultFalse
    }
    unsafe fn onFocus(&self, _: TBool) -> tresult {
        kResultOk
    }
    unsafe fn setFrame(&self, frame: *mut IPlugFrame) -> tresult {
        let frame = unsafe { ComRef::from_raw(frame) }.map(|f| f.to_com_ptr());
        if let Ok(mut slot) = self.resize.frame.lock() {
            *slot = frame;
        }
        kResultOk
    }
    unsafe fn canResize(&self) -> tresult {
        kResultTrue
    }
    unsafe fn getSize(&self, size: *mut ViewRect) -> tresult {
        let Some(r) = (unsafe { size.as_mut() }) else {
            return kInvalidArgument;
        };
        let (right, bottom) = self.size.get();
        *r = ViewRect {
            left: 0,
            top: 0,
            right,
            bottom,
        };
        kResultOk
    }
    unsafe fn checkSizeConstraint(&self, size: *mut ViewRect) -> tresult {
        let Some(r) = (unsafe { size.as_mut() }) else {
            return kInvalidArgument;
        };
        r.right = r.right.max(r.left + MIN_PLUGIN_WINDOW_WIDTH as i32);
        r.bottom = r.bottom.max(r.top + MIN_PLUGIN_WINDOW_HEIGHT as i32);
        kResultOk
    }
    unsafe fn onSize(&self, size: *mut ViewRect) -> tresult {
        let Some(r) = (unsafe { size.as_ref() }) else {
            return kInvalidArgument;
        };
        let (w, h) = ((r.right - r.left).max(1), (r.bottom - r.top).max(1));
        if let Some(window) = self.window.borrow().as_ref()
            && window.resize(LogicalSize::new(w as f32, h as f32)).is_err()
        {
            return kResultFalse;
        }
        if let Ok(mut saved) = self.session.host.saved_state.write() {
            saved.set_window_size(w as u32, h as u32);
        }
        self.size.set((w, h));
        kResultOk
    }
}
