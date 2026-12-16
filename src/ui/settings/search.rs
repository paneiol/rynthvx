use super::{Page, child, heading, settings_font, widgets};
use crate::{app::App, i18n::t};
use eframe::egui::*;

pub(super) fn field(ui: &mut Ui, rect: Rect, query: &mut String) -> bool {
    let mut field = child(ui, rect, "settings-search");
    crate::ui::theme::set_widget_corner_radius(&mut field, super::NAV_RADIUS);
    field.visuals_mut().text_edit_bg_color = Some(Color32::from_white_alpha(18));
    let id = field.make_persistent_id("query");
    if !Popup::is_any_open(ui.ctx()) && !super::shortcuts::capturing(ui.ctx()) {
        if ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::F)) {
            ui.memory_mut(|m| m.request_focus(id));
        }
        if (!query.is_empty() || ui.memory(|m| m.has_focus(id)))
            && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape))
        {
            query.clear();
            ui.memory_mut(|m| m.surrender_focus(id));
        }
    }
    let response = field.put(
        rect,
        TextEdit::singleline(query)
            .id(id)
            .font(settings_font(13.0))
            .hint_text(t("Search settings..."))
            .margin(vec2(12.0, 0.0))
            .vertical_align(Align::Center)
            .min_size(rect.size()),
    );
    response.changed()
}

// Installed only while rendering one settings page in the results panel.
// Emit page and section headings lazily so empty sections take no space.
#[derive(Clone, Default)]
struct Filter {
    page: Page,
    words: Vec<String>,
    section: String,
    description: String,
    shown: bool,
    section_shown: bool,
    inside_group: bool,
    last_visible: bool,
}

fn filter_id() -> Id {
    Id::new("settings-page-filter")
}

fn current(ui: &Ui) -> Option<Filter> {
    ui.data(|data| data.get_temp(filter_id()))
}

pub(super) fn active(ui: &Ui) -> bool {
    current(ui).is_some()
}

pub(super) fn last_visible(ui: &Ui) -> bool {
    current(ui).is_none_or(|filter| filter.last_visible)
}

pub(super) fn section(ui: &Ui, title: &str) -> bool {
    let Some(mut filter) = current(ui) else {
        return false;
    };
    filter.section = title.to_owned();
    filter.section_shown = false;
    filter.description.clear();
    filter.last_visible = false;
    ui.data_mut(|data| data.insert_temp(filter_id(), filter));
    true
}

pub(super) fn section_description(ui: &Ui, text: &str) -> bool {
    let Some(mut filter) = current(ui) else {
        return false;
    };
    filter.description = text.to_owned();
    ui.data_mut(|data| data.insert_temp(filter_id(), filter));
    true
}

// A composite editor owns its internal layout and dependent controls.
pub(super) fn group(ui: &mut Ui, labels: &[&str], show: impl FnOnce(&mut Ui)) {
    if !include(ui, labels) {
        return;
    }
    if !active(ui) {
        show(ui);
        return;
    }
    ui.data_mut(|data| {
        data.get_temp_mut_or_default::<Filter>(filter_id())
            .inside_group = true
    });
    show(ui);
    ui.data_mut(|data| {
        data.get_temp_mut_or_default::<Filter>(filter_id())
            .inside_group = false
    });
}

fn matches(filter: &Filter, labels: &[&str]) -> bool {
    let mut text = format!(
        "{} {} {} {}",
        filter.page.label(),
        filter.section,
        filter.description,
        labels.join(" ")
    )
    .to_lowercase();
    if filter.page == Page::Shortcuts {
        return filter.words.iter().all(|word| text.contains(word));
    }
    let first = labels.first().copied().unwrap_or_default();
    if first.starts_with(t("Current Cache Size")) {
        text.push(' ');
        text.push_str(&t("Clear Render Cache").to_lowercase());
    } else if first.starts_with(t("Cache Location")) {
        text.push(' ');
        text.push_str(&t("Change Cache Location…").to_lowercase());
    }
    for (label, aliases) in [
        ("Interface Language", "locale translation"),
        ("Interface Scaling", "zoom dpi size"),
        ("UI Graphics Backend", "gpu vulkan directx renderer"),
        ("Show Contextual Tooltips", "help hints"),
        ("Number of Threads Used for Rendering", "cpu cores"),
        ("Maximum Cache Size", "storage disk startup limit"),
        ("Parameter Erasing Behavior", "eraser delete remove points"),
        ("Master Monitor Gain", "volume loudness"),
        ("Buffer Size (Samples)", "latency audio buffer"),
        ("Sample Rate", "hz frequency"),
        ("Output Device", "speakers headphones playback"),
        ("Audio System", "driver asio wasapi"),
        ("Image Transparency", "opacity background"),
        ("Show Character Image", "artwork background portrait"),
        ("Export Settings", "bounce mixdown open render panel"),
    ] {
        if first == t(label) {
            text.push(' ');
            text.push_str(aliases);
            break;
        }
    }
    filter.words.iter().all(|word| text.contains(word))
}

pub(super) fn include(ui: &mut Ui, labels: &[&str]) -> bool {
    let Some(mut filter) = current(ui) else {
        return true;
    };
    if filter.inside_group {
        return true;
    }
    let visible = matches(&filter, labels);
    if visible && !filter.shown {
        heading::show(ui, filter.page.label());
        filter.shown = true;
    }
    if visible && !filter.section_shown && !filter.section.is_empty() {
        widgets::section_heading(ui, &filter.section);
        filter.section_shown = true;
    }
    filter.last_visible = visible;
    ui.data_mut(|data| data.insert_temp(filter_id(), filter));
    visible
}

pub(super) fn results(app: &mut App, ui: &mut Ui, query: &str) {
    let words: Vec<_> = query
        .to_lowercase()
        .split_whitespace()
        .map(str::to_owned)
        .collect();
    let mut any = false;
    for page in Page::ALL {
        let filter = Filter {
            page,
            words: words.clone(),
            ..Default::default()
        };
        ui.data_mut(|data| data.insert_temp(filter_id(), filter));
        let mut panel = ui.new_child(UiBuilder::new().id_salt(("settings-results", page)));
        panel.set_width(ui.available_width());
        page.show(app, &mut panel);
        let result = ui.data_mut(|data| data.remove_temp::<Filter>(filter_id()));
        if result.is_some_and(|filter| filter.shown) {
            ui.advance_cursor_after_rect(panel.min_rect());
            any = true;
        }
    }
    if !any {
        ui.weak(t("No Matching Settings"));
    }
}
