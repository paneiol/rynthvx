use crate::{
    app::App,
    i18n::t,
    synthesis::{
        settings::DurationModel,
        voice::{VoiceCatalogEntry, VoiceInventory},
    },
    ui::theme,
};
use eframe::egui::*;
use std::sync::{Arc, OnceLock};

type Scan = Arc<OnceLock<Result<Vec<DurationModel>, String>>>;

fn label(choice: Option<&DurationModel>) -> String {
    match choice {
        None => t("Automatic").to_owned(),
        Some(DurationModel::VoiceFile(name)) => crate::lformat!("Voice folder / {name}"),
        Some(DurationModel::SharedFile(path)) => crate::lformat!("Shared / {}", path.display()),
        Some(DurationModel::Predictor) => t("Independent predictor").to_owned(),
    }
}

fn scan(ui: &Ui, id: Id, entry: &VoiceCatalogEntry) -> Scan {
    if let Some(pending) = ui.ctx().data(|data| data.get_temp::<Scan>(id)) {
        return pending;
    }
    let pending = Scan::default();
    ui.ctx()
        .data_mut(|data| data.insert_temp(id, pending.clone()));
    let result = pending.clone();
    let directory = entry.directory.clone();
    let ctx = ui.ctx().clone();
    rayon::spawn(move || {
        let models = VoiceInventory::duration_models(&directory).map_err(|error| error.to_string());
        let _ = result.set(models);
        ctx.request_repaint();
    });
    pending
}

pub(super) fn show(app: &mut App, ui: &mut Ui, entry: &VoiceCatalogEntry) {
    let voice = entry.selection();
    let saved = app.synthesis.library.settings.duration_model_for(&voice);
    let mut choice = saved.cloned();
    let id = ui.make_persistent_id(("duration-model", &entry.directory));
    ui.separator();
    ui.strong(crate::lformat!(
        "Duration model for revision {}",
        entry.revision
    ));
    let text = label(saved);
    let width = ui.available_width();
    let response = theme::dropdown(id)
        .width(width)
        .truncate()
        .selected_text(&text)
        .show_ui(ui, |ui| {
            ui.set_max_width(width);
            ui.selectable_value(&mut choice, None, label(None));
            let pending = scan(ui, id, entry);
            match pending.get() {
                None => {
                    ui.spinner();
                }
                Some(Err(error)) => super::error_label(ui, error),
                Some(Ok(models)) => {
                    if saved.is_some_and(|model| !models.contains(model)) {
                        super::error_label(ui, t("The selected model is missing or incompatible."));
                    }
                    for model in models {
                        ui.selectable_value(&mut choice, Some(model.clone()), label(Some(model)));
                    }
                }
            }
        });
    response.response.on_hover_text(text);
    if response.inner.is_none() {
        ui.ctx().data_mut(|data| data.remove::<Scan>(id));
    }
    if choice.as_ref() != saved {
        app.synthesis.set_duration_model(voice, choice);
    }
}
