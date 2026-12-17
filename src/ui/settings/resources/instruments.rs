use super::{
    super::widgets::{row, toggle_hint},
    layout::{FolderRow, RowAction, folder_row, section, text_button},
};
use crate::{
    app::App,
    i18n::t,
    synthesis::{
        install::{Kind, folder},
        instruments::{InstrumentSettings, controller, rooms},
        settings::SynthesisSettings,
    },
};
use eframe::egui::*;
use std::path::PathBuf;

pub(super) fn show(app: &mut App, ui: &mut Ui) {
    app.synthesis.instruments.ensure_scan(ui.ctx());
    let mut settings = app.synthesis.library.settings.instruments.clone();
    let before = settings.clone();
    let can_rescan = !app.synthesis.instruments.is_scanning();
    let (mut add, mut rescan) = (false, false);
    let open = section(ui, "instruments", t("Instruments"), true, |ui| {
        add = text_button(ui, t("+ Add Folder"), true);
        rescan = text_button(ui, t("Rescan"), can_rescan);
    });
    if add {
        app.pick_async(crate::dialogs::DialogSpec::new(), crate::dialogs::PickMode::Folder, ui.ctx(), |app, paths| {
            if let Some(path) = paths.and_then(|mut paths| paths.drain(..).next()) {
                let mut settings = app.synthesis.library.settings.instruments.clone();
                add_source(&mut settings, path);
                app.synthesis.set_instrument_settings(settings);
            }
        });
    }
    if rescan {
        app.synthesis.rescan_instruments();
    }
    if open {
        folders(app, ui, &mut settings);
        ui.add_space(6.0);
        options(app, ui, &mut settings);
        if let Some(error) = &app.synthesis.instruments.scan_error {
            crate::ui::resource_manager::error_label(ui, error.clone());
        }
    }
    if settings != before {
        app.synthesis.set_instrument_settings(settings);
    }
}

fn folders(app: &mut App, ui: &mut Ui, settings: &mut InstrumentSettings) {
    let default = super::default_folder(app, ui, folder(Kind::Instrument));
    let mut remove = None;
    for index in 0..settings.sources.len() {
        if default.as_deref() == Some(settings.sources[index].as_path()) {
            continue;
        }
        match folder_row(ui, FolderRow::new(&settings.sources[index])) {
            Some(RowAction::Show) => super::reveal(app, &settings.sources[index]),
            Some(RowAction::Change) => {
                let spec = crate::dialogs::DialogSpec::new().directory(&settings.sources[index]);
                app.pick_async(spec, crate::dialogs::PickMode::Folder, ui.ctx(), move |app, paths| {
                    if let Some(path) = paths.and_then(|mut paths| paths.drain(..).next()) {
                        let mut settings = app.synthesis.library.settings.instruments.clone();
                        if index < settings.sources.len() {
                            settings.sources.remove(index);
                            add_source(&mut settings, path);
                            app.synthesis.set_instrument_settings(settings);
                        }
                    }
                });
            }
            Some(RowAction::Remove) => remove = Some(index),
            None => {}
        }
    }
    if let Some(index) = remove {
        settings.sources.remove(index);
    }
}

fn options(app: &mut App, ui: &mut Ui, settings: &mut InstrumentSettings) {
    row(ui, t("Room Pack"), |ui| {
        if ui.button(t("Browse…")).clicked() {
            let spec = crate::dialogs::DialogSpec::new().filter(&["drirpack"]);
            app.pick_async(spec, crate::dialogs::PickMode::File, ui.ctx(), |app, paths| {
                let Some(path) = paths.and_then(|mut paths| paths.drain(..).next()) else {
                    return;
                };
                match rooms::load(&path) {
                    Ok(_) => {
                        let mut settings = app.synthesis.library.settings.instruments.clone();
                        settings.room_pack = Some(path);
                        app.synthesis.set_instrument_settings(settings);
                    }
                    Err(error) => app.error = Some(error),
                }
            });
        }
        if let Some(path) = settings.room_pack() {
            ui.add(Label::new(path.file_name().unwrap_or_default().to_string_lossy()).truncate())
                .on_hover_text(path.display().to_string());
        }
    });
    let installed = controller::installed();
    ui.add_enabled_ui(installed || settings.local_performance, |ui| {
        toggle_hint(
            ui,
            t("Offline Performance (Experimental)"),
            (!installed).then_some(t("Optional instrument performance controller is not installed.")),
            &mut settings.local_performance,
        );
    });
}

fn add_source(settings: &mut InstrumentSettings, path: PathBuf) {
    let is_default = folder(Kind::Instrument)
        .ok()
        .is_some_and(|root| SynthesisSettings::canonical_same(&root, &path));
    if !is_default
        && !settings
            .sources
            .iter()
            .any(|existing| SynthesisSettings::canonical_same(existing, &path))
    {
        settings.sources.push(path);
    }
}
