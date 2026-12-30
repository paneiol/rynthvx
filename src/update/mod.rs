mod install;
mod plugin;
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
    manual: bool,
    ready: Option<tempfile::TempDir>,
    waiting_for_host: bool,
}
enum Event {
    Checked(Option<release::Update>),
    Downloaded(tempfile::TempDir, bool),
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
        self.manual = manual;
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
                if self.visible
                    || (!self.manual
                        && update.version.to_string() != env!("CARGO_PKG_VERSION")
                        && self.prefs.ignored != update.version.to_string())
                {
                    self.offer = Some(update);
                    self.visible = true;
                    ctx.request_repaint();
                }
            }
            Ok(Event::Checked(None)) => self.message = Some(t("RynthVX is up to date.").into()),
            Err(error) => self.message = Some(error),
            Ok(Event::Downloaded(dir, in_use)) => {
                self.waiting_for_host = in_use;
                return Some(dir);
            }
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
        updater.ready = Some(dir);
    }
    if updater.ready.is_some() && !updater.waiting_for_host {
        if app.editor.dirty() {
            use crate::ui::prompt::{Choice, unsaved};
            match unsaved(ctx, t("Update and restart")) {
                Some(Choice::Discard) => {}
                Some(Choice::Save) => {
                    if !app.save_project(false) {
                        return;
                    }
                }
                Some(Choice::Cancel) => {
                    app.updater.ready = None;
                    app.updater.visible = false;
                    return;
                }
                None => return,
            }
        }
        if let Some(dir) = app.updater.ready.take() {
            match install::start(dir, app.path.as_deref()) {
                Ok(()) => {
                    app.updater.visible = false;
                    app.perform_file(FileAction::Close, ctx);
                    return;
                }
                Err(error) => app.updater.message = Some(error),
            }
        }
    }
    let updater = &mut app.updater;
    if !updater.visible {
        return;
    }
    let mut dismiss = false;
    let mut download = false;
    let mut retry = false;
    let modal = Modal::new(Id::new("updates"))
        .frame(crate::ui::prompt::form_frame())
        .show(ctx, |ui| {
            ui.set_width(410.);
            ui.heading(t("Check for Updates"));
            ui.add_space(10.);
            if updater.waiting_for_host {
                ui.label(t(
                    "The RynthVX plug-in is in use. Close its host, then try again.",
                ));
                ui.horizontal(|ui| {
                    retry = ui.button(t("Try again")).clicked();
                    dismiss = ui.button(t("Cancel")).clicked();
                });
            } else if let Some(update) = &updater.offer {
                ui.strong(format!("RynthVX {}", update.version));
                let reinstall = update.version.to_string() == env!("CARGO_PKG_VERSION");
                if reinstall {
                    ui.label(t("RynthVX is up to date."));
                }
                let url = format!("{}/tag/v{}", release::REPO, update.version);
                if ui.link(t("Release notes")).clicked() {
                    if let Err(error) = open::that_detached(&url) {
                        app.error = Some(error.to_string());
                    }
                }
                eframe::egui::ScrollArea::vertical()
                    .max_height(220.)
                    .show(ui, |ui| {
                        for line in update
                            .notes
                            .lines()
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                        {
                            if let Some(item) =
                                line.strip_prefix("- ").or_else(|| line.strip_prefix("* "))
                            {
                                ui.label(format!("• {item}"));
                            } else if line.starts_with('#') {
                                ui.strong(line.trim_start_matches('#').trim());
                            } else {
                                ui.label(line);
                            }
                        }
                    });
                if plugin {
                    ui.label(t(
                        "The RynthVX plug-in is in use. Close its host before installing.",
                    ));
                }
                ui.add_space(8.);
                ui.horizontal_wrapped(|ui| {
                    if plugin {
                        if ui.button(t("Download installer")).clicked() {
                            if let Err(error) = open::that_detached(format!(
                                "{}/download/v{}/{}",
                                release::REPO,
                                update.version,
                                release::FILE
                            )) {
                                app.error = Some(error.to_string());
                            }
                        }
                    } else if ui
                        .button(t(if reinstall {
                            "Reinstall and restart"
                        } else {
                            "Update and restart"
                        }))
                        .clicked()
                    {
                        download = true;
                    }
                    if ui
                        .button(t(if reinstall {
                            "Close"
                        } else {
                            "Remind me tomorrow"
                        }))
                        .clicked()
                    {
                        if !reinstall {
                            updater.prefs.ignored.clear();
                            updater.prefs.last_check = now();
                        }
                        dismiss = true;
                    }
                    if !reinstall && ui.button(t("Skip this version")).clicked() {
                        updater.prefs.ignored = update.version.to_string();
                        dismiss = true;
                    }
                });
            } else if let Some(message) = &updater.message {
                ui.label(message);
                if ui.link(t("Release notes")).clicked() {
                    if let Err(error) = open::that_detached(release::REPO) {
                        app.error = Some(error.to_string());
                    }
                }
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
        updater.run(ctx, move || check_host(update.download()?));
    } else if retry && let Some(dir) = updater.ready.take() {
        updater.waiting_for_host = false;
        updater.downloading = true;
        updater.run(ctx, move || check_host(dir));
    } else if dismiss || (modal.should_close() && !updater.downloading) {
        updater.ready = None;
        updater.waiting_for_host = false;
        updater.offer = None;
        updater.message = None;
        updater.visible = false;
        if let Err(e) = updater.save() {
            app.error = Some(e);
        }
        ctx.request_repaint();
    }
}

fn check_host(dir: tempfile::TempDir) -> Result<Event, String> {
    Ok(Event::Downloaded(dir, plugin::in_use()?))
}
