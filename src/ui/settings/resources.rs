mod advanced;
mod instruments;
mod layout;
mod models;
mod phoneme;
mod voices;

use crate::app::App;
use eframe::egui::*;
use std::path::{Path, PathBuf};

pub(super) fn title_actions(app: &mut App, ui: &mut Ui, available: Rect) {
    if !available.is_positive() {
        return;
    }
    let label = crate::i18n::t("Open Product Manager ↗");
    let text_width = ui
        .painter()
        .layout_no_wrap(
            label.to_owned(),
            TextStyle::Button.resolve(ui.style()),
            ui.visuals().text_color(),
        )
        .size()
        .x;
    let width = (text_width + 2.0 * ui.spacing().button_padding.x).min(available.width());
    let rect = Rect::from_center_size(
        pos2(available.right() - width * 0.5, available.center().y),
        vec2(width, 28.0),
    );
    if ui.put(rect, Button::new(label).truncate()).clicked() {
        app.voice_manager = true;
        app.settings = false;
    }
}

pub(super) fn show(app: &mut App, ui: &mut Ui) {
    use super::search::{active, group};
    use crate::i18n::t;
    if active(ui) {
        group(ui, &[t("Open Product Manager ↗")], |ui| {
            if ui.button(t("Open Product Manager ↗")).clicked() {
                app.voice_manager = true;
                app.settings = false;
            }
        });
    }
    let add = t("+ Add Folder");
    let rescan = t("Rescan");
    group(
        ui,
        &[
            t("Library Sources"),
            t("PC Companion"),
            t("Browse PC Library…"),
            t("Pairing code"),
        ],
        |ui| crate::ui::library_sources::settings_section(app, ui),
    );
    group(ui, &[t("Voices"), add, rescan, "voicebank"], |ui| {
        voices::show(app, ui)
    });
    group(ui, &[t("Phoneme Data"), add], |ui| phoneme::show(app, ui));
    group(
        ui,
        &[
            t("Instruments"),
            add,
            rescan,
            t("Room Pack"),
            t("Offline Performance (Experimental)"),
        ],
        |ui| instruments::show(app, ui),
    );
    group(
        ui,
        &[
            t("Pronunciation Models"),
            t("+ Add File"),
            add,
            rescan,
            "f0.dnni",
            "R2 STD",
            "Synthesizer V Studio Flat",
        ],
        |ui| models::show(app, ui),
    );
    group(
        ui,
        &[
            t("Advanced Overrides"),
            t("Phoneme Data per Version"),
            t("Conversion BIN"),
            t("Force Unified Phoneme Data for Legacy Voices"),
            t("DUR Key (R3)"),
            t("Auxiliary Key"),
        ],
        |ui| advanced::show(app, ui),
    );
}

fn default_folder(app: &mut App, ui: &mut Ui, root: Result<PathBuf, String>) -> Option<PathBuf> {
    use layout::{FolderRow, RowAction, folder_row};
    let path = match root {
        Ok(path) => path,
        Err(error) => {
            crate::ui::resource_manager::error_label(ui, error);
            return None;
        }
    };
    let row = FolderRow {
        is_default: true,
        ..FolderRow::new(&path)
    };
    if let Some(RowAction::Show) = folder_row(ui, row) {
        reveal(app, &path);
    }
    Some(path)
}

fn reveal(app: &mut App, path: &Path) {
    if let Err(error) = rynthvx::platform::open_in_file_manager(path) {
        app.error = Some(error);
    }
}

fn pick_folder(start: Option<&Path>) -> Option<PathBuf> {
    let dialog = crate::dialogs::FileDialog::new();
    match start {
        Some(path) => dialog.set_directory(path),
        None => dialog,
    }
    .pick_folder()
}
