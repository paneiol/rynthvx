use super::{family_filter::toggle, language_code, language_name};
use crate::synthesis::voice::{VoiceCatalog, VoiceCatalogEntry};
use crate::ui::theme::BUTTON;
use eframe::egui::*;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Section {
    Language,
    Genre,
    Vendor,
}

#[derive(Clone, Default)]
pub(super) struct PickerFacets {
    languages: BTreeSet<String>,
    genres: BTreeSet<String>,
    vendors: BTreeSet<String>,
    open: Option<Section>,
}

#[derive(Default)]
struct Options {
    languages: Vec<String>,
    genres: Vec<String>,
    vendors: Vec<(String, String)>,
}

impl Options {
    fn collect(catalog: Option<&VoiceCatalog>, loadable_only: bool) -> Self {
        let mut languages = BTreeSet::new();
        let mut genres = BTreeSet::new();
        let mut vendors = BTreeMap::new();
        if let Some(catalog) = catalog {
            for entry in &catalog.entries {
                if loadable_only && !entry.availability.is_loadable() {
                    continue;
                }
                for language in &entry.languages {
                    let code = language_code(language);
                    if !code.is_empty() {
                        languages.insert(code.to_owned());
                    }
                }
                for genre in &entry.genres {
                    let genre = genre.trim();
                    if !genre.is_empty() {
                        genres.insert(genre.to_owned());
                    }
                }
                let vendor = entry.vendor.trim();
                if !vendor.is_empty() {
                    vendors.entry(vendor.to_owned()).or_insert_with(|| {
                        let display = entry.localized_vendor().trim();
                        if display.is_empty() { vendor.to_owned() } else { display.to_owned() }
                    });
                }
            }
        }
        const ORDER: [&str; 11] = ["ZH", "YUE", "JA", "EN", "KO", "ES", "PT-BR", "IT", "FR", "DE", "VI"];
        let mut languages: Vec<String> = languages.into_iter().collect();
        languages.sort_by(|a, b| {
            let rank = |code: &str| ORDER.iter().position(|&known| known == code).unwrap_or(ORDER.len());
            rank(a).cmp(&rank(b)).then_with(|| a.cmp(b))
        });
        let genres = genres.into_iter().collect();
        let mut vendors: Vec<_> = vendors.into_iter().collect();
        vendors.sort_by(|a, b| a.1.to_lowercase().cmp(&b.1.to_lowercase()).then_with(|| a.1.cmp(&b.1)));
        Self { languages, genres, vendors }
    }
}

impl PickerFacets {
    pub(super) fn matches(&self, entry: &VoiceCatalogEntry) -> bool {
        let language = self.languages.is_empty()
            || entry.languages.iter().any(|value| self.languages.contains(language_code(value)));
        let genre = self.genres.is_empty()
            || entry.genres.iter().any(|value| self.genres.contains(value.trim()));
        let vendor = self.vendors.is_empty() || self.vendors.contains(entry.vendor.trim());
        language && genre && vendor
    }

    fn active(&self) -> bool {
        !self.languages.is_empty() || !self.genres.is_empty() || !self.vendors.is_empty()
    }

    pub(super) fn show(
        &mut self,
        ui: &mut Ui,
        catalog: Option<&VoiceCatalog>,
        loadable_only: bool,
        scanning: bool,
    ) -> bool {
        let options = Options::collect(catalog, loadable_only);
        let before = (self.languages.clone(), self.genres.clone(), self.vendors.clone());
        if catalog.is_some() && !scanning {
            self.languages.retain(|value| options.languages.contains(value));
            self.genres.retain(|value| options.genres.contains(value));
            self.vendors.retain(|value| options.vendors.iter().any(|(vendor, _)| vendor == value));
        }
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(5.0, 4.0);
            for (section, label, count) in [
                (Section::Language, crate::i18n::t("Language"), self.languages.len()),
                (Section::Genre, crate::i18n::t("Genre"), self.genres.len()),
                (Section::Vendor, crate::i18n::t("Vendor"), self.vendors.len()),
            ] {
                let text = if count == 0 { label.to_owned() } else { format!("{} · {count}", label) };
                let selected = self.open == Some(section) || count > 0;
                if toggle(ui, &text, selected).clicked() {
                    self.open = (self.open != Some(section)).then_some(section);
                }
            }
            if self.active() && toggle(ui, crate::i18n::t("Clear"), false).clicked() {
                self.languages.clear();
                self.genres.clear();
                self.vendors.clear();
            }
        });
        if let Some(section) = self.open {
            Frame::new()
                .fill(BUTTON().gamma_multiply(0.45))
                .inner_margin(6)
                .corner_radius(4)
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    match section {
                        Section::Language => {
                            ui.horizontal_wrapped(|ui| {
                                ui.spacing_mut().item_spacing = vec2(5.0, 4.0);
                                if toggle(ui, crate::i18n::t("All"), self.languages.is_empty()).clicked() {
                                    self.languages.clear();
                                }
                                for code in &options.languages {
                                    let selected = self.languages.contains(code);
                                    if toggle(ui, code, selected).on_hover_text(language_name(code)).clicked() {
                                        if selected {
                                            self.languages.remove(code);
                                        } else {
                                            self.languages.insert(code.clone());
                                        }
                                    }
                                }
                            });
                        }
                        Section::Genre => {
                            if toggle(ui, crate::i18n::t("All"), self.genres.is_empty()).clicked() {
                                self.genres.clear();
                            }
                            ScrollArea::vertical()
                                .id_salt("voice-genre-filter")
                                .max_height(150.0)
                                .auto_shrink([false, true])
                                .show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    for genre in &options.genres {
                                        let mut selected = self.genres.contains(genre);
                                        if crate::ui::panels::controls::checkbox(ui, &mut selected, genre).changed() {
                                            if selected {
                                                self.genres.insert(genre.clone());
                                            } else {
                                                self.genres.remove(genre);
                                            }
                                        }
                                    }
                                });
                        }
                        Section::Vendor => {
                            if toggle(ui, crate::i18n::t("All"), self.vendors.is_empty()).clicked() {
                                self.vendors.clear();
                            }
                            ScrollArea::vertical()
                                .id_salt("voice-vendor-filter")
                                .max_height(150.0)
                                .auto_shrink([false, true])
                                .show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    for (vendor, display) in &options.vendors {
                                        let mut selected = self.vendors.contains(vendor);
                                        if crate::ui::panels::controls::checkbox(ui, &mut selected, display).changed() {
                                            if selected {
                                                self.vendors.insert(vendor.clone());
                                            } else {
                                                self.vendors.remove(vendor);
                                            }
                                        }
                                    }
                                });
                        }
                    }
                });
        }
        before != (self.languages.clone(), self.genres.clone(), self.vendors.clone())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::synthesis::voice::{VoiceAvailability, VoiceRevision};

    fn entry(language: &str, genre: &str, vendor: &str) -> VoiceCatalogEntry {
        VoiceCatalogEntry {
            configuration: None, database_id: "test".into(), revision: VoiceRevision::release(101),
            model_version: None, family: None, directory: Default::default(),
            display_name: "Test".into(), vendor: vendor.into(),
            localized_names: Default::default(), localized_vendors: Default::default(),
            genres: vec![genre.into()], gender: None, pitch_range: None,
            languages: vec![language.into()], icon: None, portrait: None,
            availability: VoiceAvailability::Loadable,
        }
    }

    #[test]
    fn filters_use_language_aliases_and_intersect_across_facets() {
        let mut filters = PickerFacets::default();
        filters.languages.extend(["JA".into(), "EN".into()]);
        filters.genres.insert("Pop".into());
        filters.vendors.insert("Studio".into());
        assert!(filters.matches(&entry("english-arpabet", "Pop", "Studio")));
        assert!(filters.matches(&entry("ja", " Pop ", "Studio")));
        assert!(!filters.matches(&entry("zh", "Pop", "Studio")));
        assert!(!filters.matches(&entry("en", "Rock", "Studio")));
        assert!(!filters.matches(&entry("en", "Pop", "Other")));
    }

    #[test]
    fn loadable_only_options_exclude_unavailable_banks_and_deduplicate_aliases() {
        let mut unsupported = entry("ko", "Jazz", "Other");
        unsupported.availability = VoiceAvailability::Unsupported("test".into());
        let catalog = VoiceCatalog { entries: vec![
            entry("en", "Pop", "Studio"), entry("english", "Rock", "Studio"), unsupported
        ], warnings: vec![] };
        let opts = Options::collect(Some(&catalog), true);
        assert_eq!(opts.languages, vec!["EN"]);
        assert_eq!(opts.genres, vec!["Pop", "Rock"]);
        assert_eq!(opts.vendors, vec![("Studio".into(), "Studio".into())]);
        assert!(Options::collect(Some(&catalog), false).languages.iter().any(|s| s == "KO"));
    }
}
