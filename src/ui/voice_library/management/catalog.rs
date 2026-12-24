use super::{
    super::{family_name, language_name},
    Sort, State,
};
use crate::{
    app::App,
    synthesis::{
        settings::VoiceSelection,
        voice::{VoiceCatalogEntry, VoiceProductKey},
    },
};
use eframe::egui::{Context, Id};
use std::{collections::BTreeMap, sync::Arc};

pub(super) fn selection(entry: &VoiceCatalogEntry) -> VoiceSelection {
    VoiceSelection {
        database_id: entry.database_id.clone(),
        revision: entry.revision,
    }
}

/// Everything the filtered, sorted product list depends on. While none of it
/// changes (scrolling, hovering, opening menus) the list is reused instead of
/// being rebuilt every frame.
#[derive(Clone, PartialEq, Eq)]
struct EntriesKey {
    generation: u64,
    language: &'static str,
    has_catalog: bool,
    current: Option<VoiceSelection>,
    query: String,
    sort: Sort,
    filters: super::filters::Filters,
    versions: BTreeMap<VoiceProductKey, VoiceSelection>,
}

struct EntriesCache {
    key: EntriesKey,
    entries: Arc<Vec<VoiceCatalogEntry>>,
}

impl EntriesKey {
    fn new(app: &App, state: &State) -> Self {
        Self {
            generation: app.synthesis.library.generation(),
            language: crate::i18n::language().key(),
            has_catalog: app.synthesis.library.catalog().is_some(),
            current: app.voice_selection(),
            query: state.query.trim().to_lowercase(),
            sort: state.sort,
            filters: state.filters.clone(),
            versions: state.versions.clone(),
        }
    }
}

pub(super) fn entries(app: &App, state: &State, ctx: &Context) -> Arc<Vec<VoiceCatalogEntry>> {
    let key = EntriesKey::new(app, state);
    let id = Id::new("voice-manager-entries-cache");
    if let Some(cache) = ctx.data(|data| data.get_temp::<Arc<EntriesCache>>(id))
        && cache.key == key
    {
        return cache.entries.clone();
    }
    let entries = Arc::new(compute(app, state, &key));
    ctx.data_mut(|data| {
        data.insert_temp(
            id,
            Arc::new(EntriesCache {
                key,
                entries: entries.clone(),
            }),
        );
    });
    entries
}

fn compute(app: &App, state: &State, key: &EntriesKey) -> Vec<VoiceCatalogEntry> {
    let mut banks: BTreeMap<VoiceProductKey, &VoiceCatalogEntry> = BTreeMap::new();
    if let Some(catalog) = app.synthesis.library.catalog() {
        for entry in &catalog.entries {
            if !state.filters.matches(entry) {
                continue;
            }
            let matches = key.query.is_empty()
                || entry
                    .localized_display_name()
                    .to_lowercase()
                    .contains(&key.query)
                || entry.localized_vendor().to_lowercase().contains(&key.query)
                || family_name(entry).to_lowercase().contains(&key.query)
                || entry.languages.iter().any(|s| {
                    language_name(s).contains(&key.query) || s.to_lowercase().contains(&key.query)
                });
            if !matches {
                continue;
            }
            let product = entry.product_key();
            let preferred_version = key.versions.get(&product);
            let is_version = |candidate: &VoiceCatalogEntry| {
                preferred_version.is_some_and(|selected| {
                    selected.database_id == candidate.database_id
                        && selected.revision == candidate.revision
                })
            };
            let is_current = |candidate: &VoiceCatalogEntry| {
                key.current.as_ref().is_some_and(|selected| {
                    selected.database_id == candidate.database_id
                        && selected.revision == candidate.revision
                })
            };
            let rank = |candidate: &VoiceCatalogEntry| {
                (
                    is_version(candidate),
                    is_current(candidate),
                    candidate.availability.preference(),
                    candidate.revision,
                )
            };
            match banks.get(&product) {
                Some(current) if rank(entry) <= rank(current) => {}
                _ => {
                    banks.insert(product, entry);
                }
            }
        }
    }
    let mut entries: Vec<_> = banks.into_values().cloned().collect();
    entries.sort_by(|a, b| {
        let category =
            super::super::selector::category_of(a).cmp(&super::super::selector::category_of(b));
        if !category.is_eq() {
            return category;
        }
        let names = || {
            a.localized_display_name()
                .to_lowercase()
                .cmp(&b.localized_display_name().to_lowercase())
                .then_with(|| a.localized_display_name().cmp(b.localized_display_name()))
                .then_with(|| a.database_id.cmp(&b.database_id))
        };
        match state.sort {
            Sort::Default => names(),
            Sort::Name => names(),
            Sort::NameReverse => names().reverse(),
            Sort::Version => b.revision.cmp(&a.revision).then_with(names),
        }
    });
    entries
}
