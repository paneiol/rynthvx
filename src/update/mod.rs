mod install;
mod release;

use crate::{
    app::{App, FileAction},
    i18n::t,
    settings_store,
};
use eframe::egui::{Context, Id, Modal};
use serde::{Deserialize, Serialize};
use std::{
    sync::mpsc::{self, Receiver, TryRecvError},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

#[derive(Default, Deserialize, Serialize)]
struct Preferences {
    last_check: u64,
    ignored: String,
}
#[derive(Default)]
pub(crate) struct Updater {
    prefs: Preferences,
    initialized: bool,
    worker: Option<Receiver<Result<Event, String>>>,
    visible: bool,
    offer: Option<release::Update>,
    message: Option<String>,
    downloading: bool,
}
enum Event {
    Checked(Option<release::Update>),
    Downloaded(tempfile::TempDir),
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
impl Updater {
    fn initialize(&mut self) {
        self.prefs = settings_store::path("updates.json")
            .and_then(|p| settings_store::load(&p))
            .unwrap_or_default();
        self.initialized = true;
    }
    pub fn visible(&self) -> bool {
        self.visible
    }
    fn save(&self) -> Result<(), String> {
        settings_store::save(&settings_store::path("updates.json")?, &self.prefs)
    }
    fn run(&mut self, ctx: &Context, job: impl FnOnce() -> Result<Event, String> + Send + 'static) {
        let (tx, rx) = mpsc::channel();
        let ctx = ctx.clone();
        self.worker = Some(rx);
        std::thread::spawn(move || {
            let _ = tx.send(job());
            ctx.request_repaint();
        });
    }
    pub fn check(&mut self, ctx: &Context, manual: bool) {
        if cfg!(target_os = "ios") {
            let _ = (ctx, manual);
            return;
        }
        if !self.initialized {
            self.initialize();
        }
        self.visible = manual;
        if self.worker.is_some() {
            return;
        }
        self.prefs.last_check = now();
        let _ = self.save();
        self.message = None;
        self.run(ctx, || release::latest().map(Event::Checked));
    }
    fn poll(&mut self, ctx: &Context) -> Option<tempfile::TempDir> {
        let rx = self.worker.as_ref()?;
        let result = match rx.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return None,
            Err(_) => Err("Update worker stopped".into()),
        };
        self.worker = None;
        self.downloading = false;
        match result {
            Ok(Event::Checked(Some(update))) => {
                if self.visible || self.prefs.ignored != update.version.to_string() {
                    self.offer = Some(update);
                    self.visible = true;
                    ctx.request_repaint();
                }
            }
            Ok(Event::Checked(None)) => self.message = Some(t("RynthVX is up to date.").into()),
            Err(error) => self.message = Some(error),
            Ok(Event::Downloaded(dir)) => return Some(dir),
        }
        None
    }
}

pub(crate) fn dialog(app: &mut App, ctx: &Context) {
    // iOS apps are updated by reinstalling a sideloaded build, not by
    // downloading a desktop installer.
    if cfg!(target_os = "ios") {
        let _ = (app, ctx);
        return;
    }
    let plugin = app.host.is_plugin();
    let blocked = app.recording.active()
        || app.recording.has_dialog()
        || app.pending.is_some()
        || app.first_run.is_some()
        || app.gesture.is_some()
        || app.lyric.is_some()
        || app.bpm_edit.is_some()
        || app.time_edit.is_some()
        || app.fill_lyrics.is_some()
        || app.group_gesture.is_some()
        || app.rename.is_some()
        || app.editor.is_editing()
        || app.settings
        || app.about
        || app.error.is_some();
    let updater = &mut app.updater;
    if !updater.initialized {
        updater.initialize();
    }
    if !plugin && !updater.visible && updater.worker.is_none() {
        let remaining = updater
            .prefs
            .last_check
            .saturating_add(86400)
            .saturating_sub(now());
        if remaining == 0 || remaining > 86400 {
            updater.check(ctx, false);
        } else {
            ctx.request_repaint_after(Duration::from_secs(remaining));
        }
    }
    if blocked {
        return;
    }
    if let Some(dir) = updater.poll(ctx) {
        if app.editor.dirty() {
            updater.message = Some(t("Save your project before updating.").into());
        } else {
            match install::start(dir, app.path.as_deref()) {
                Ok(()) => {
                    updater.visible = false;
                    app.request_file(FileAction::Close, ctx);
                    return;
                }
                Err(e) => updater.message = Some(e),
            }
        }
    }
    if !updater.visible {
        return;
    }
    let mut dismiss = false;
    let mut download = false;
    let modal = Modal::new(Id::new("updates"))
        .frame(crate::ui::prompt::form_frame())
        .show(ctx, |ui| {
            ui.set_width(410.);
            ui.heading(t("Check for Updates"));
            ui.add_space(10.);
            if let Some(update) = &updater.offer {
                ui.strong(format!("RynthVX {}", update.version));
                ui.hyperlink_to(
                    t("Release notes"),
                    format!("{}/tag/v{}", release::REPO, update.version),
                );
                if !plugin && app.editor.dirty() {
                    ui.label(t("Save your project before updating."));
                } else {
                    ui.label(t("Close your DAW before installing the update."));
                }
                ui.add_space(8.);
                ui.horizontal_wrapped(|ui| {
                    if !plugin
                        && !app.editor.dirty()
                        && ui.button(t("Update and restart")).clicked()
                    {
                        download = true;
                    }
                    if ui.button(t("Later")).clicked() {
                        dismiss = true;
                    }
                    if ui.button(t("Don't remind me again")).clicked() {
                        updater.prefs.ignored = update.version.to_string();
                        dismiss = true;
                    }
                });
            } else if let Some(message) = &updater.message {
                ui.label(message);
                ui.hyperlink_to(t("Release notes"), release::REPO);
                dismiss = ui.button(t("Close")).clicked();
            } else {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(t(if updater.downloading {
                        "Downloading update..."
                    } else {
                        "Checking for updates..."
                    }));
                });
            }
        });
    if download && let Some(update) = updater.offer.take() {
        updater.downloading = true;
        updater.run(ctx, move || update.download().map(Event::Downloaded));
    } else if dismiss || (modal.should_close() && !updater.downloading) {
        updater.offer = None;
        updater.message = None;
        updater.visible = false;
        if let Err(e) = updater.save() {
            app.error = Some(e);
        }
        ctx.request_repaint();
    }
}
