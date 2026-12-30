mod experiments;
pub(crate) mod artwork;
mod language;
mod management;
mod panel;
mod parameters;
pub(crate) use parameters::control as parameter_control;
mod unison;
mod tuning;
mod sv1_defaults;
mod paths;
mod duration_key;
mod duration_model;
mod engine_tag;
pub(crate) mod selector;
pub(crate) use selector::{donor_picker, vocoder_picker};
mod family_filter;
mod picker_facets;
mod vocal_modes;
mod style_presets;
pub use style_presets::PresetLibrary;
mod mode_controls;
mod mode_knob;
mod mode_value;

use super::theme::*;
use super::resource_manager::error_label;
use crate::{
    app::App,
    synthesis::voice::{VoiceCatalogEntry, VoiceFamily},
};
use eframe::egui::*;

pub use management::content as manager_content;
pub use panel::show;
pub use paths::{add_source, choose_phoneme_data};
pub use selector::popup;

pub fn dialogs(app: &mut App, ctx: &Context) {
    style_presets::dialog(app, ctx);
}

fn selected_entry(app: &App) -> Option<&VoiceCatalogEntry> {
    app.synthesis.library.entry(&app.voice_selection()?)
}

fn family_name(entry: &VoiceCatalogEntry) -> &'static str {
    match entry.family {
        Some(VoiceFamily::R1Std) => "R1 STD",
        Some(VoiceFamily::R2Std) => "R2 STD",
        Some(VoiceFamily::Sv1) => if entry.database_id.starts_with("flat:"){ "R2 AI Flat" }else{ "R2 AI" },
        Some(VoiceFamily::Sv2Compatible) => "R2 AI",
        Some(VoiceFamily::Sv2) => "R3 AI 2",
        Some(VoiceFamily::Vocaloid7) => "VOCALOID7",
        Some(VoiceFamily::Vocaloid6) => "VOCALOID6",
        None => crate::i18n::t("Unknown Format"),
    }
}

fn text(ui: &mut Ui, value: impl Into<WidgetText>) {
    ui.add(Label::new(value).selectable(false).wrap());
}

fn weak(ui: &mut Ui, value: impl Into<String>) {
    text(ui, RichText::new(value).color(MUTED()));
}

fn language_code(language: &str) -> &str {
    match language {
        "mandarin" | "mandarin-xsampa" | "zh" | "ZH" => "ZH",
        "english" | "english-arpabet" | "en" | "EN" => "EN",
        "japanese" | "japanese-romaji" | "ja" | "JA" => "JA",
        "spanish" | "spanish-xsampa" | "es" | "ES" => "ES",
        "cantonese" | "cantonese-xsampa" | "yue" | "YUE" => "YUE",
        "korean" | "korean-xsampa" | "ko" | "KO" => "KO",
        "italian" | "italian-xsampa" | "it" | "IT" => "IT",
        "french" | "french-xsampa" | "fr" | "FR" => "FR",
        "german" | "german-xsampa" | "de" | "DE" => "DE",
        "portuguese" | "portuguese-xsampa" | "pt" | "pt-BR" | "PT" | "PT-BR" => "PT-BR",
        "vietnamese" | "vietnamese-xsampa" | "vi" | "VI" => "VI",
        other => other,
    }
}

fn language_name(language: &str) -> &str {
    match language_code(language) {
        "ZH" => crate::i18n::t("Mandarin Chinese"),
        "EN" => crate::i18n::t("English"),
        "JA" => crate::i18n::t("Japanese"),
        "ES" => crate::i18n::t("Spanish"),
        "YUE" => crate::i18n::t("Cantonese Chinese"),
        "KO" => crate::i18n::t("Korean"),
        "IT" => crate::i18n::t("Italian"),
        "FR" => crate::i18n::t("French"),
        "DE" => crate::i18n::t("German"),
        "PT-BR" => crate::i18n::t("Portuguese"),
        "VI" => crate::i18n::t("Vietnamese"),
        other => other,
    }
}
