//! PC companion browser and batch download dialog (Phase 7).
//!
//! Connects to a `rynthvx-companion` server on the local network with an
//! address, port and pairing code, lists the shared library catalog with
//! installed state, and queues selected revisions for verified downloads.

use crate::app::App;
use crate::i18n::t;
use crate::synthesis::companion::{
    DownloadQueue, JobState, ServerInfo, SourceCatalog, SourceClient, SourceProduct, format_token,
    normalize_token,
};
use crate::synthesis::install::{self, Kind};
use crate::synthesis::voice::VoiceRevision;
use crate::ui::icons::{Icon, IconButton};
use crate::ui::resource_manager::{self, ACCENT as RM_ACCENT, CARD, INK, SURFACE};
use crate::ui::theme::*;
use eframe::egui::*;
use std::collections::BTreeSet;
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::Duration;

type ConnectResult = Result<(ServerInfo, SourceCatalog), String>;
type SelectionKey = (Kind, String, VoiceRevision);

pub struct State {
    pub open: bool,
    host: String,
    port: String,
    token: String,
    pending: Option<Receiver<ConnectResult>>,
    client: Option<SourceClient>,
    catalog: Option<SourceCatalog>,
    server_name: String,
    connected: bool,
    error: Option<String>,
    queue: Option<DownloadQueue>,
    queue_error: Option<String>,
    selected: BTreeSet<SelectionKey>,
    filter: String,
    completed_seen: BTreeSet<u64>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            open: false,
            host: String::new(),
            port: "47810".to_owned(),
            token: String::new(),
            pending: None,
            client: None,
            catalog: None,
            server_name: String::new(),
            connected: false,
            error: None,
            queue: None,
            queue_error: None,
            selected: BTreeSet::new(),
            filter: String::new(),
            completed_seen: BTreeSet::new(),
        }
    }
}

impl Drop for State {
    fn drop(&mut self) {
        if let Some(mut queue) = self.queue.take() {
            queue.shutdown();
        }
    }
}

pub fn dialogs(app: &mut App, ctx: &Context) {
    poll(app, ctx);
    if !app.library_sources.open {
        return;
    }
    let mut close = false;
    let modal = Modal::new(Id::new("library-sources-dialog"))
        .backdrop_color(Color32::from_black_alpha(115))
        .frame(
            Frame::new()
                .fill(SURFACE)
                .corner_radius(5)
                .stroke(Stroke::new(1., Color32::from_rgb(50, 50, 50))),
        )
        .show(ctx, |ui| {
            let size = (ctx.content_rect().size() - vec2(32., 40.))
                .min(vec2(1040., 680.))
                .max(vec2(280., 280.));
            ui.set_width(size.x);
            ui.set_max_height(size.y);
            ui.horizontal(|ui| {
                let (logo, _) = ui.allocate_exact_size(Vec2::splat(24.), Sense::hover());
                Icon::Brand.paint(ui, logo, Color32::WHITE);
                ui.label(
                    RichText::new(t("Library Sources"))
                        .font(section_title_font())
                        .size(18.)
                        .color(INK),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    close = ui
                        .add(
                            IconButton::new(Icon::Close, t("Close Library Sources"))
                                .size(Vec2::splat(28.))
                                .icon_size(15.),
                        )
                        .clicked();
                });
            });
            ui.separator();
            ScrollArea::vertical()
                .id_salt("library-sources-scroll")
                .auto_shrink([false, false])
                .max_height(size.y - 64.)
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    connection(&mut app.library_sources, ui);
                    catalog(&mut app.library_sources, ui);
                    queue(&mut app.library_sources, ui);
                });
        });
    close = close
        || (modal.is_top_modal
            && !modal.any_popup_open
            && ctx.input_mut(|input| input.consume_key(Modifiers::NONE, Key::Escape)));
    if close {
        app.library_sources.open = false;
    }
}

pub fn settings_section(app: &mut App, ui: &mut Ui) {
    ui.label(
        RichText::new(t(
            "Install voicebanks and instruments from a PC running rynthvx-companion on the same local network. The companion shares only the folders you pass to it, and pairing uses the code it prints.",
        ))
        .size(12.)
        .color(MUTED()),
    );
    ui.add_space(6.);
    ui.horizontal(|ui| {
        if ui.button(t("Browse PC Library…")).clicked() {
            app.library_sources.open = true;
            app.settings = false;
        }
        if app.library_sources.connected {
            ui.label(
                RichText::new(crate::lformat!(
                    "Connected to {}",
                    app.library_sources.server_name
                ))
                .size(12.)
                .color(GREEN),
            );
        }
    });
}

fn poll(app: &mut App, ctx: &Context) {
    let mut connected = None;
    if let Some(rx) = &app.library_sources.pending {
        match rx.try_recv() {
            Ok(Ok((info, catalog))) => {
                app.library_sources.pending = None;
                connected = Some((info, catalog));
            }
            Ok(Err(error)) => {
                app.library_sources.pending = None;
                app.library_sources.error = Some(error);
            }
            Err(TryRecvError::Empty) => ctx.request_repaint_after(Duration::from_millis(120)),
            Err(TryRecvError::Disconnected) => {
                app.library_sources.pending = None;
                app.library_sources.error =
                    Some("The connection attempt stopped unexpectedly.".to_owned());
            }
        }
    }
    if let Some((info, catalog)) = connected {
        disconnect(&mut app.library_sources);
        let state = &mut app.library_sources;
        let Ok(port) = state.port.trim().parse::<u16>() else {
            state.error = Some("Enter a valid port number.".to_owned());
            ctx.request_repaint();
            return;
        };
        let client = SourceClient::new(state.host.trim().to_owned(), port, &state.token);
        match install::root().map(|root| root.join("Imports")) {
            Ok(staging) => {
                if let Err(error) = std::fs::create_dir_all(&staging) {
                    state.queue_error =
                        Some(format!("Cannot create {}: {error}", staging.display()));
                } else {
                    state.queue = Some(DownloadQueue::new(client.clone(), staging, None));
                }
            }
            Err(error) => state.queue_error = Some(error),
        }
        state.client = Some(client);
        state.server_name = info.name;
        state.catalog = Some(catalog);
        state.connected = true;
        state.error = None;
        state.filter.clear();
    }

    let snapshot = app
        .library_sources
        .queue
        .as_ref()
        .map(DownloadQueue::snapshot)
        .unwrap_or_default();
    let mut active = false;
    let mut newly_completed = false;
    for job in &snapshot {
        match job.state {
            JobState::Queued | JobState::Running => active = true,
            JobState::Completed => {
                if app.library_sources.completed_seen.insert(job.id) {
                    newly_completed = true;
                }
            }
            _ => {}
        }
    }
    if active {
        ctx.request_repaint_after(Duration::from_millis(150));
    }
    if app.library_sources.pending.is_some() {
        ctx.request_repaint_after(Duration::from_millis(120));
    }
    if newly_completed {
        app.synthesis.rescan_voices();
        app.synthesis.rescan_instruments();
    }
}

fn disconnect(state: &mut State) {
    if let Some(mut queue) = state.queue.take() {
        queue.shutdown();
    }
    state.client = None;
    state.catalog = None;
    state.server_name.clear();
    state.connected = false;
    state.selected.clear();
    state.completed_seen.clear();
    state.error = None;
}

fn start_connect(state: &mut State) {
    let mut host = state.host.trim().to_owned();
    if let Some(rest) = host.strip_prefix("http://") {
        host = rest.trim_end_matches('/').to_owned();
    }
    let mut port_text = state.port.trim().to_owned();
    if let Some((left, right)) = host.rsplit_once(':')
        && !left.contains(':')
        && !left.is_empty()
        && let Ok(parsed) = right.parse::<u16>()
    {
        host = left.to_owned();
        port_text = parsed.to_string();
    }
    let Ok(port) = port_text.parse::<u16>() else {
        state.error = Some("Enter a valid port number.".to_owned());
        return;
    };
    let token = normalize_token(&state.token);
    if host.is_empty() {
        state.error = Some("Enter the PC's address.".to_owned());
        return;
    }
    if token.is_empty() {
        state.error = Some("Enter the pairing code shown by the companion.".to_owned());
        return;
    }
    state.host = host.clone();
    state.port = port.to_string();
    state.token = format_token(&token);
    let client = SourceClient::new(host, port, &token);
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let result = client
            .health()
            .and_then(|info| client.catalog().map(|catalog| (info, catalog)));
        let _ = tx.send(result);
    });
    state.pending = Some(rx);
    state.error = None;
}

fn connection(state: &mut State, ui: &mut Ui) {
    ui.add_space(4.);
    ui.label(RichText::new(t("PC on local network")).size(15.).color(INK));
    ui.label(
        RichText::new(t(
            "Run rynthvx-companion on your PC, then enter the address and pairing code it prints.",
        ))
        .size(12.)
        .color(MUTED()),
    );
    ui.add_space(8.);
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new(t("Address")).size(12.).color(MUTED()));
        ui.add(
            TextEdit::singleline(&mut state.host)
                .hint_text("192.168.1.20")
                .desired_width(170.),
        );
        ui.label(RichText::new(t("Port")).size(12.).color(MUTED()));
        ui.add(TextEdit::singleline(&mut state.port).desired_width(64.));
        ui.label(RichText::new(t("Pairing code")).size(12.).color(MUTED()));
        ui.add(
            TextEdit::singleline(&mut state.token)
                .hint_text("XXXX-XXXX-XXXX-XXXX")
                .desired_width(170.),
        );
    });
    ui.add_space(6.);
    let connecting = state.pending.is_some();
    let can_connect = !connecting
        && !state.host.trim().is_empty()
        && !normalize_token(&state.token).is_empty()
        && state.port.trim().parse::<u16>().is_ok();
    ui.horizontal_wrapped(|ui| {
        let label = if state.connected {
            t("Reconnect")
        } else {
            t("Connect")
        };
        if resource_manager::action_button(ui, label, vec2(120., 32.), can_connect, state.connected)
            .clicked()
        {
            start_connect(state);
        }
        if connecting {
            ui.spinner();
            ui.label(RichText::new(t("Connecting…")).color(MUTED()));
        }
        if state.connected {
            ui.label(
                RichText::new(crate::lformat!("Connected to {}", state.server_name)).color(GREEN),
            );
            if resource_manager::action_button(ui, t("Disconnect"), vec2(110., 32.), true, true)
                .clicked()
            {
                disconnect(state);
            }
        }
    });
    if let Some(error) = &state.error {
        ui.add_space(4.);
        resource_manager::error_label(ui, error.clone());
    }
    if let Some(error) = &state.queue_error {
        resource_manager::error_label(ui, error.clone());
    }
}

fn catalog(state: &mut State, ui: &mut Ui) {
    if state.catalog.is_none() {
        return;
    }
    ui.add_space(14.);
    ui.separator();
    ui.add_space(8.);
    ui.horizontal(|ui| {
        let count = state.catalog.as_ref().map(|catalog| catalog.products.len()).unwrap_or(0);
        ui.label(RichText::new(t("Catalog")).size(15.).color(INK));
        ui.label(
            RichText::new(crate::lformat!("{} products", count))
                .size(12.)
                .color(MUTED()),
        );
    });
    ui.add_space(4.);
    ui.add(
        TextEdit::singleline(&mut state.filter)
            .hint_text(t("Search library"))
            .desired_width(240.),
    );
    ui.add_space(6.);

    let query = state.filter.trim().to_lowercase();
    let mut downloads: Vec<(SourceProduct, VoiceRevision)> = Vec::new();
    let mut toggles: Vec<SelectionKey> = Vec::new();
    let mut shown = 0usize;
    if let Some(catalog) = &state.catalog {
        for product in &catalog.products {
            let haystack =
                format!("{} {} {}", product.name, product.vendor, product.id).to_lowercase();
            if !query.is_empty() && !haystack.contains(&query) {
                continue;
            }
            shown += 1;
            let library = install::folder_path(product.kind).ok();
            Frame::new()
                .fill(CARD)
                .corner_radius(8)
                .inner_margin(12)
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new(&product.name).size(15.).strong().color(INK));
                        ui.label(
                            RichText::new(kind_label(product.kind))
                                .size(11.)
                                .color(MUTED()),
                        );
                        if !product.vendor.is_empty() {
                            ui.label(RichText::new(&product.vendor).size(12.).color(MUTED()));
                        }
                    });
                    if !product.languages.is_empty() {
                        ui.label(
                            RichText::new(format!(
                                "{}: {}",
                                t("Languages"),
                                product.languages.join(", ")
                            ))
                            .size(11.)
                            .color(MUTED()),
                        );
                    }
                    if product.revisions.is_empty() {
                        ui.label(RichText::new(t("No revisions available.")).size(12.).color(MUTED()));
                    }
                    for revision in &product.revisions {
                        let key = (product.kind, product.id.clone(), revision.revision);
                        let installed = library.as_ref().is_some_and(|library| {
                            library
                                .join(&product.id)
                                .join(revision.revision.to_string())
                                .exists()
                        });
                        ui.horizontal_wrapped(|ui| {
                            if installed {
                                ui.label(
                                    RichText::new(crate::lformat!(
                                        "Installed · revision {}",
                                        revision.revision
                                    ))
                                    .size(12.)
                                    .color(GREEN),
                                );
                            } else {
                                let mut checked = state.selected.contains(&key);
                                if ui
                                    .checkbox(
                                        &mut checked,
                                        crate::lformat!("Revision {}", revision.revision),
                                    )
                                    .changed()
                                {
                                    toggles.push(key);
                                }
                            }
                            ui.label(
                                RichText::new(format_bytes(revision.bytes))
                                    .size(11.)
                                    .color(MUTED()),
                            );
                            if !installed && ui.small_button(t("Download")).clicked() {
                                downloads.push((product.clone(), revision.revision));
                            }
                        });
                    }
                });
            ui.add_space(8.);
        }
    }
    for key in toggles {
        if !state.selected.remove(&key) {
            state.selected.insert(key);
        }
    }
    if !downloads.is_empty()
        && let Some(queue) = &state.queue
    {
        for (product, revision) in downloads {
            queue.enqueue(product, revision);
        }
    }
    if shown == 0 {
        ui.label(RichText::new(t("No products match.")).size(12.).color(MUTED()));
    }

    let selected_count = state.selected.len();
    if selected_count > 0 && state.catalog.is_some() {
        let selected_bytes: u64 = state
            .selected
            .iter()
            .filter_map(|(kind, id, revision)| {
                state
                    .catalog
                    .as_ref()?
                    .products
                    .iter()
                    .find(|product| product.kind == *kind && product.id == *id)?
                    .revision(*revision)
                    .map(|revision| revision.bytes)
            })
            .sum();
        ui.add_space(4.);
        let mut clicked = false;
        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new(crate::lformat!(
                    "{} selected · {}",
                    selected_count,
                    format_bytes(selected_bytes)
                ))
                .size(12.)
                .color(MUTED()),
            );
            let enabled = state.queue.is_some();
            if resource_manager::action_button(
                ui,
                t("Download Selected"),
                vec2(180., 34.),
                enabled,
                false,
            )
            .clicked()
            {
                clicked = true;
            }
        });
        if clicked {
            let keys: Vec<SelectionKey> = std::mem::take(&mut state.selected).into_iter().collect();
            if let (Some(queue), Some(catalog)) = (&state.queue, &state.catalog) {
                for key in keys {
                    if let Some(product) = catalog
                        .products
                        .iter()
                        .find(|product| product.kind == key.0 && product.id == key.1)
                    {
                        queue.enqueue(product.clone(), key.2);
                    }
                }
            }
        }
    }
}

fn queue(state: &mut State, ui: &mut Ui) {
    let Some(queue) = &state.queue else {
        return;
    };
    let snapshot = queue.snapshot();
    if snapshot.is_empty() {
        return;
    }
    ui.add_space(14.);
    ui.separator();
    ui.add_space(8.);
    ui.horizontal(|ui| {
        ui.label(RichText::new(t("Downloads")).size(15.).color(INK));
        if ui.small_button(t("Clear Finished")).clicked() {
            queue.clear_finished();
        }
    });
    ui.add_space(4.);
    let mut cancel: Vec<u64> = Vec::new();
    let mut retry: Vec<u64> = Vec::new();
    for job in &snapshot {
        Frame::new()
            .fill(CARD)
            .corner_radius(8)
            .inner_margin(12)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new(crate::lformat!(
                            "{} · revision {}",
                            job.product_name, job.revision
                        ))
                        .size(13.)
                        .strong()
                        .color(INK),
                    );
                    match &job.state {
                        JobState::Queued => {
                            ui.label(RichText::new(t("Queued")).size(12.).color(MUTED()));
                        }
                        JobState::Running => {
                            ui.label(
                                RichText::new(crate::lformat!(
                                    "{} / {}",
                                    format_bytes(job.done_bytes),
                                    format_bytes(job.total_bytes)
                                ))
                                .size(12.)
                                .color(MUTED()),
                            );
                        }
                        JobState::Completed => {
                            ui.label(RichText::new(t("Installed")).size(12.).color(GREEN));
                        }
                        JobState::Failed(message) => {
                            ui.label(
                                RichText::new(crate::i18n::message(message))
                                    .size(12.)
                                    .color(Color32::from_rgb(218, 142, 126)),
                            );
                        }
                        JobState::Cancelled => {
                            ui.label(
                                RichText::new(t("Cancelled"))
                                    .size(12.)
                                    .color(Color32::from_rgb(218, 170, 100)),
                            );
                        }
                    }
                    if matches!(job.state, JobState::Queued | JobState::Running)
                        && ui.small_button(t("Cancel")).clicked()
                    {
                        cancel.push(job.id);
                    }
                    if matches!(job.state, JobState::Failed(_) | JobState::Cancelled)
                        && ui.small_button(t("Retry")).clicked()
                    {
                        retry.push(job.id);
                    }
                });
                if matches!(job.state, JobState::Queued | JobState::Running) {
                    let fraction = if job.total_bytes > 0 {
                        (job.done_bytes as f32 / job.total_bytes as f32).clamp(0., 1.)
                    } else {
                        0.
                    };
                    let (rect, _) =
                        ui.allocate_exact_size(vec2(ui.available_width().min(520.), 8.), Sense::hover());
                    ui.painter()
                        .rect_filled(rect, 4.0, Color32::from_rgb(52, 52, 52));
                    let filled =
                        Rect::from_min_size(rect.min, vec2(rect.width() * fraction, rect.height()));
                    ui.painter().rect_filled(filled, 4.0, RM_ACCENT);
                }
            });
        ui.add_space(6.);
    }
    for id in cancel {
        queue.cancel(id);
    }
    for id in retry {
        queue.retry(id);
    }
}

fn kind_label(kind: Kind) -> &'static str {
    match kind {
        Kind::R3Voice => "R3 AI 2",
        Kind::R2Voice => "R2 AI",
        Kind::R2FlatVoice => "R2 Flat",
        Kind::Instrument => t("Instrument"),
    }
}

fn format_bytes(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["B", "KB", "MB", "GB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024. && unit + 1 < UNITS.len() {
        value /= 1024.;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} {}", UNITS[unit])
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}
