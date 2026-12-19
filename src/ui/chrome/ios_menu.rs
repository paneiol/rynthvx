//! Native iPadOS main-menu snapshot and command dispatch.
//!
//! The menu definitions mirror the egui menus in this module. Rust owns the
//! labels, enabled/checked state and actions; UIKit only renders the serialized
//! tree and returns stable command ids. Keeping this module compilable on every
//! platform lets the schema and id codecs be tested without an iOS SDK.

use super::edit;
use crate::{
    app::{App, FileAction, MidiImportMode},
    model::RetakeComponent,
    synthesis::{settings::VoiceSelection, voice::VoiceFamily},
    ui::{self, state::Column, voice_library},
};
use eframe::egui::{Context, Rect, pos2, vec2};
use serde::Serialize;
use std::sync::{Mutex, OnceLock};

#[derive(Serialize)]
struct Snapshot {
    menus: Vec<Menu>,
}

#[derive(Serialize)]
struct Menu {
    id: String,
    title: String,
    enabled: bool,
    children: Vec<Node>,
}

impl Menu {
    fn new(id: &str, title: impl Into<String>, enabled: bool, children: Vec<Node>) -> Self {
        Self { id: id.into(), title: title.into(), enabled, children }
    }
}

#[derive(Serialize)]
#[serde(tag = "kind")]
pub(crate) enum Node {
    #[serde(rename = "action")]
    Action { id: String, title: String, enabled: bool, checked: bool },
    #[serde(rename = "submenu")]
    Submenu { id: String, title: String, enabled: bool, children: Vec<Node> },
    #[serde(rename = "separator")]
    Separator,
    #[serde(rename = "header")]
    Header { title: String },
}

impl Node {
    pub(crate) fn action(id: impl Into<String>, title: impl Into<String>, enabled: bool) -> Self {
        Self::Action { id: id.into(), title: title.into(), enabled, checked: false }
    }

    pub(crate) fn check(
        id: impl Into<String>,
        title: impl Into<String>,
        enabled: bool,
        checked: bool,
    ) -> Self {
        Self::Action { id: id.into(), title: title.into(), enabled, checked }
    }

    pub(crate) fn submenu(
        id: impl Into<String>,
        title: impl Into<String>,
        enabled: bool,
        children: Vec<Node>,
    ) -> Self {
        Self::Submenu { id: id.into(), title: title.into(), enabled, children }
    }

    pub(crate) fn separator() -> Self {
        Self::Separator
    }

    pub(crate) fn header(title: impl Into<String>) -> Self {
        Self::Header { title: title.into() }
    }
}

fn text(value: &str) -> String {
    crate::i18n::t(value).to_owned()
}

fn application_menu(interactive: bool) -> Menu {
    Menu::new(
        "application",
        "RynthVX",
        interactive,
        vec![
            Node::action("app.about", text("About RynthVX"), true),
            Node::action("app.settings", text("Settings"), true),
        ],
    )
}

fn file_menu(app: &App, interactive: bool) -> Menu {
    let recent = app.preferences.recent_projects.clone();
    let mut recent_children = Vec::new();
    for (index, path) in recent.iter().enumerate() {
        let name = path.file_name().map_or_else(
            || path.display().to_string(),
            |name| name.to_string_lossy().into_owned(),
        );
        recent_children.push(Node::action(format!("file.recent/{index}"), name, path.exists()));
    }
    recent_children.push(Node::separator());
    recent_children.push(Node::action(
        "file.clear_recent",
        text("Clear Recent Projects"),
        true,
    ));

    let vocal_formats = rynthvx::project_import::vocals::FORMATS
        .iter()
        .map(|&(label, format, _)| {
            Node::action(format!("file.export.vocals/{format}"), label, app.can_export_vocals())
        })
        .collect();
    let export = Node::submenu(
        "file.export",
        text("Export"),
        true,
        vec![
            Node::action("file.export.render", text("Render Panel (Export as Audio)"), true),
            Node::action("file.export.midi", text("Export as Midi..."), true),
            Node::submenu(
                "file.export.vocals",
                text("Vocal Project"),
                true,
                vocal_formats,
            ),
            Node::action(
                "file.export.ust",
                text("Export current group as UST..."),
                app.can_export_current_group_ust(),
            ),
        ],
    );

    Menu::new(
        "file",
        text("File"),
        interactive,
        vec![
            Node::action("file.new", text("New"), true),
            Node::action("file.open", text("Open..."), true),
            Node::submenu("file.open_recent", text("Open Recent"), !recent.is_empty(), recent_children),
            Node::separator(),
            Node::action("file.save", text("Save"), true),
            Node::action("file.save_as", text("Save As..."), app.can_save_project_as()),
            Node::separator(),
            Node::action("file.import", text("Import..."), true),
            Node::action("file.import_tracks", text("Import as Tracks..."), true),
            Node::action("file.import_audio", text("Import Audio..."), true),
            export,
            Node::separator(),
            Node::action("file.recovery_folder", text("Open Recovery Folder"), true),
        ],
    )
}

fn edit_menu(app: &App, interactive: bool) -> Menu {
    let selected = edit::selected(app);
    let clipboard = selected && !app.editor.track_focus;
    let notes = edit::notes_context(app);
    Menu::new(
        "edit",
        text("Edit"),
        interactive,
        vec![
            Node::action(
                "edit.undo",
                crate::lformat!("Undo {}", crate::i18n::message(app.editor.undo_label())),
                app.editor.can_undo(),
            ),
            Node::action("edit.redo", text("Redo"), app.editor.can_redo()),
            Node::separator(),
            Node::action("edit.select_all", text("Select All"), true),
            Node::action("edit.select_all_notes", text("Select All Notes"), notes),
            Node::action(
                "edit.select_notes_before",
                text("Select All Notes Before Playhead"),
                notes,
            ),
            Node::action(
                "edit.select_notes_after",
                text("Select All Notes After Playhead"),
                notes,
            ),
            Node::check(
                "edit.sync_parameters",
                text("Sync Parameters with Note Movement"),
                true,
                app.preferences.sync_note_parameters,
            ),
            Node::action("edit.unselect", text("Unselect"), true),
            Node::action("edit.delete", text("Delete Selection"), selected),
            Node::separator(),
            Node::action("edit.copy", text("Copy"), clipboard),
            Node::action("edit.cut", text("Cut"), clipboard),
            Node::action("edit.paste", text("Paste"), edit::can_paste(app)),
        ],
    )
}

fn view_menu(app: &App, interactive: bool) -> Menu {
    let mut children = vec![
        Node::check(
            "view.time_tracks",
            text("Show Tempo and Time Signature Tracks"),
            true,
            app.show_time_tracks,
        ),
        Node::check(
            "view.collapse_arrangement",
            text("Collapse Arrangement"),
            true,
            app.view.arrangement_collapsed,
        ),
        Node::check(
            "view.arrangement_first",
            text("Arrangement Above Piano Roll"),
            true,
            app.view.arrangement_first,
        ),
        Node::separator(),
    ];
    for (index, column) in Column::PANELS.into_iter().enumerate() {
        children.push(Node::check(
            format!("view.column/{index}"),
            column.label(),
            true,
            app.view.columns.contains(&column),
        ));
    }
    children.push(Node::separator());
    children.push(Node::action("view.settings", text("Settings"), true));
    Menu::new("view", text("View"), interactive, children)
}

fn modify_menu(app: &App, interactive: bool) -> Menu {
    let notes = edit::notes_selected(app);
    let vocal = edit::vocal_notes_selected(app);
    let can_transpose = edit::can_transpose(app);
    let can_split_unison = !app.editor.is_editing()
        && app.editor.unison_split_count().is_ok_and(|count| count > 1)
        && app.voice_inventory().and_then(|voice| voice.configuration.as_ref())
            .is_some_and(|config| config.family == VoiceFamily::Sv2);
    Menu::new(
        "modify",
        text("Modify"),
        interactive,
        vec![
            Node::header(text("Notes")),
            Node::action("modify.insert_lyrics", text("Insert Lyrics..."), vocal),
            Node::action("modify.shift_lyrics_right", text("Shift Lyrics to the Right"), vocal),
            Node::action("modify.shift_lyrics_left", text("Shift Lyrics to the Left"), vocal),
            Node::separator(),
            Node::action("modify.reset_phonemes", text("Reset Phonemes"), vocal),
            Node::action("modify.reset_pitch", text("Reset Pitch"), vocal),
            Node::action("modify.reset_timing", text("Reset Timing and Phonemes"), vocal),
            Node::action(
                "modify.mute",
                text(edit::mute_label(app)),
                edit::can_toggle_mute(app),
            ),
            Node::action("modify.reset_detuned", text("Reset Detuned Notes"), notes),
            Node::separator(),
            Node::header(text("Parameters")),
            Node::action(
                "modify.simplify_parameters",
                text("Simplify Parameters"),
                ui::lanes::can_simplify(app),
            ),
            Node::action("modify.create_anchors", text("Create Anchor Points"), vocal),
            Node::action(
                "modify.trace_pitch",
                text("Trace Pitch into Control Points"),
                ui::modify_dialogs::can_trace_pitch(app),
            ),
            Node::separator(),
            Node::header(text("Score Making")),
            Node::action("modify.snap_to_grid", text("Snap to Grid"), edit::can_snap_to_grid(app)),
            Node::action("modify.smart_quantize", text("Smart Quantization..."), notes),
            Node::action("modify.remove_silences", text("Remove Short Silences..."), notes),
            Node::separator(),
            Node::action("modify.transpose", text("Transpose..."), can_transpose),
            Node::action("modify.semitone_up", text("Shift Up by one semitone"), can_transpose),
            Node::action("modify.semitone_down", text("Shift Down by one semitone"), can_transpose),
            Node::action("modify.octave_up", text("Shift Up by an Octave"), can_transpose),
            Node::action("modify.octave_down", text("Shift Down by an Octave"), can_transpose),
            Node::separator(),
            Node::action("modify.merge_groups", text("Merge Groups"), app.editor.can_merge_groups()),
            Node::action("modify.unlink_group", text("Unlink Group"), edit::can_unlink_groups(app)),
            Node::action("modify.split_unison", text("Split Unison into Tracks"), can_split_unison),
        ],
    )
}

fn auto_process_menu(app: &App, interactive: bool) -> Menu {
    let selection = app.editor.retake_selection().ok().flatten();
    let can_analyze = app.target_audio_track().is_some() && !app.editor.is_editing();
    Menu::new(
        "auto_process",
        text("Auto-Process"),
        interactive,
        vec![
            Node::header(text("Melody")),
            Node::action(
                "auto.ornament",
                text("Ornament Selected Notes..."),
                edit::vocal_notes_selected(app),
            ),
            Node::separator(),
            Node::header(text("AI Retakes")),
            Node::action(
                "retake.create",
                text("Generate a New Take"),
                ui::retakes::unavailable(app, RetakeComponent::All).is_none(),
            ),
            Node::action(
                "retake.next",
                text("Select the Next Take"),
                selection.as_ref().is_some_and(|selection| selection.can_step(1)),
            ),
            Node::action(
                "retake.previous",
                text("Select the Previous Take"),
                selection.as_ref().is_some_and(|selection| selection.can_step(-1)),
            ),
            Node::action(
                "retake.prune",
                text("Crop to Active Takes"),
                selection.as_ref().is_some_and(|selection| selection.can_prune),
            ),
            Node::separator(),
            Node::header(text("Audio Analysis")),
            Node::action("auto.extract_notes", text("Extract Notes from Audio..."), can_analyze),
            Node::action("auto.detect_tempo", text("Detect Tempo"), can_analyze),
        ],
    )
}

fn voice_command_id(selection: &VoiceSelection) -> String {
    let encoded = serde_json::to_string(selection).expect("voice selection is serializable");
    format!("project.voice/{encoded}")
}

fn parse_voice_command(id: &str) -> Option<VoiceSelection> {
    serde_json::from_str(id.strip_prefix("project.voice/")?).ok()
}

fn project_menu(app: &App, interactive: bool) -> Menu {
    let track_id = app.editor.current_track().id;
    let instrumental = app.editor.current_track().is_instrumental();
    let instrument = app.editor.current_track().is_instrument();
    let current_track = app.editor.track;
    let has_previous_track = app.editor.adjacent_track(-1).is_some();
    let has_next_track = app.editor.adjacent_track(1).is_some();
    let tracks: Vec<_> = app.editor.project.tracks.iter()
        .map(|track| (track.id, track.name.clone()))
        .collect();
    let mut track_children = vec![
        Node::action("project.track.previous", text("Go to the Previous Track"), has_previous_track),
        Node::action("project.track.next", text("Go to the Next Track"), has_next_track),
    ];
    if !tracks.is_empty() {
        track_children.push(Node::separator());
        for (id, name) in tracks {
            track_children.push(Node::check(
                format!("project.track.select/{id}"),
                name,
                true,
                id == current_track,
            ));
        }
    }

    let selected_voice = app.voice_selection();
    let catalog = app.synthesis.library.catalog();
    let entries = voice_library::selector::representative_entries(
        catalog,
        selected_voice.as_ref(),
        true,
    );
    let mut modern = Vec::new();
    let mut legacy = Vec::new();
    for entry in entries {
        let selection = entry.selection();
        let item = Node::check(
            voice_command_id(&selection),
            entry.localized_display_name(),
            true,
            selected_voice.as_ref() == Some(&selection),
        );
        if matches!(entry.family, Some(VoiceFamily::Sv2 | VoiceFamily::Sv2Compatible)) {
            modern.push(item);
        } else {
            legacy.push(item);
        }
    }
    let mut voice_children = vec![
        Node::action("project.voice.select", text("Select a Voice..."), true),
        Node::action("project.voice.manage", text("Manage Voices"), true),
        Node::action("project.voice.unload", text("Unload the Voice"), app.has_voice()),
    ];
    if !modern.is_empty() || !legacy.is_empty() {
        voice_children.push(Node::separator());
        voice_children.extend(modern);
        if !legacy.is_empty() {
            voice_children.push(Node::separator());
            voice_children.push(Node::header(text("Version 1 Voices")));
            voice_children.extend(legacy);
        }
    }

    let active_reference = app.editor.reference;
    let references: Vec<(u64, String)> = if instrumental {
        Vec::new()
    } else {
        app.editor.current_track().visible_references().enumerate()
            .map(|(index, reference)| {
                let name = app.editor.project.group(&reference.group_id)
                    .map(|group| app.editor.current_track().group_display_name(group).into_owned())
                    .unwrap_or_else(|| text("Untitled Group"));
                (reference.id, format!("{}: {}", index + 1, name))
            })
            .collect()
    };
    let mut group_children = vec![
        Node::action(
            "project.group.previous",
            text("Go to the Previous Group"),
            app.editor.adjacent_group(-1).is_some(),
        ),
        Node::action(
            "project.group.next",
            text("Go to the Next Group"),
            app.editor.adjacent_group(1).is_some(),
        ),
    ];
    let has_references = !references.is_empty();
    if has_references {
        group_children.push(Node::separator());
        for (id, label) in references {
            group_children.push(Node::check(
                format!("project.group.select/{track_id}/{id}"),
                label,
                true,
                Some(id) == active_reference,
            ));
        }
    }

    let mut children = vec![
        Node::header(text("Tracks")),
        Node::check(
            "project.track.mute",
            text("Current Track: Mute"),
            true,
            app.editor.current_track_muted(),
        ),
        Node::check(
            "project.track.solo",
            text("Current Track: Solo"),
            true,
            app.editor.current_track_soloed(),
        ),
        Node::action("project.track.reset_mixer", text("Current Track: Reset Mixer"), true),
        Node::separator(),
        Node::action("project.track.add_voice", text("Add Voice Track..."), true),
        Node::action("project.track.add_instrument", text("Add Instrument Track..."), true),
        Node::action("project.track.add_audio", text("Add Audio Track..."), true),
        Node::submenu("project.track.go", text("Go to Track"), true, track_children),
        Node::separator(),
        Node::header(text("Groups")),
        Node::action("project.group.insert", text("Insert New Group at Playhead"), !instrumental),
    ];
    if instrument {
        children.push(Node::action("project.instrument.select", text("Select Instrument"), true));
    }
    children.push(Node::submenu(
        "project.voice",
        text("Set Voice"),
        !instrumental && !instrument,
        voice_children,
    ));
    children.push(Node::submenu(
        "project.group.go",
        text("Go to Group"),
        !instrumental && has_references,
        group_children,
    ));
    Menu::new("project", text("Project"), interactive, children)
}

fn transport_menu(app: &App, interactive: bool) -> Menu {
    let playing = app.editor.transport.playing;
    Menu::new(
        "transport",
        text("Transport"),
        interactive,
        vec![
            Node::header(text("Playback")),
            Node::action("transport.play", text("Play"), !playing),
            Node::action(
                "transport.record",
                text("Record"),
                !app.recording.has_dialog()
                    && (app.recording.active() || !app.editor.current_track().is_instrumental()),
            ),
            Node::action("transport.pause", text("Pause"), playing),
            Node::action("transport.stop", text("Stop"), true),
            Node::check(
                "transport.loop",
                text("Loop Playback"),
                true,
                app.editor.transport.looping,
            ),
            Node::action(
                "transport.loop_selection",
                text("Loop Over Selected Notes"),
                app.editor.selected_notes_span().is_some(),
            ),
            Node::check(
                "transport.metronome",
                text("Metronome"),
                true,
                app.synthesis.metronome_enabled(),
            ),
            Node::check(
                "transport.follow_playhead",
                text("Follow Playhead"),
                true,
                app.preferences.follow_playhead,
            ),
            Node::separator(),
            Node::header(text("Position")),
            Node::action("transport.seek_start", text("Seek to the Beginning"), true),
            Node::action("transport.seek_end", text("Seek to the End"), true),
            Node::action("transport.seek_measure", text("Seek to Measure..."), true),
            Node::action("transport.playhead_forward", text("Move Playhead Forward"), true),
            Node::action("transport.playhead_backward", text("Move Playhead Backward"), true),
        ],
    )
}

fn snapshot(app: &mut App, interactive: bool) -> Snapshot {
    // Keep the application menu first: Objective-C installs it into
    // UIMenuApplication and inserts all subsequent menus as its siblings.
    Snapshot {
        menus: vec![
            application_menu(interactive),
            file_menu(app, interactive),
            edit_menu(app, interactive),
            view_menu(app, interactive),
            modify_menu(app, interactive),
            Menu::new(
                "articulation",
                text("Articulation"),
                interactive,
                ui::instruments::articulation::native_menu(app),
            ),
            auto_process_menu(app, interactive),
            project_menu(app, interactive),
            transport_menu(app, interactive),
            Menu::new("scripts", text("Scripts"), interactive, ui::scripts::native_menu(app)),
            Menu::new(
                "help",
                text("Help"),
                interactive,
                vec![Node::action("help.about", text("About RynthVX"), true)],
            ),
        ],
    }
}

fn dispatch(app: &mut App, ctx: &Context, id: &str) {
    match id {
        "app.about" | "help.about" => app.about = true,
        "app.settings" | "view.settings" => app.settings = true,
        "file.new" => app.request_file(FileAction::New, ctx),
        "file.open" => app.request_file(FileAction::Open, ctx),
        "file.clear_recent" => app.preferences.recent_projects.clear(),
        "file.save" => {
            app.save_project(false);
        }
        "file.save_as" => {
            app.save_project(true);
        }
        "file.import" => app.request_file(FileAction::ImportMidi, ctx),
        "file.import_tracks" => app.begin_midi_import(MidiImportMode::Tracks, ctx),
        "file.import_audio" | "project.track.add_audio" => app.import_audio(None, ctx),
        "file.export.render" => app.open_render_panel(),
        "file.export.midi" => app.export_midi(),
        "file.export.ust" => app.export_current_group_ust(),
        "file.recovery_folder" => app.open_recovery_folder(),
        "edit.undo" => app.editor.undo(),
        "edit.redo" => app.editor.redo(),
        "edit.select_all" => edit::select_all(app),
        "edit.select_all_notes" => edit::select_all_notes(app),
        "edit.select_notes_before" => edit::select_notes_before(app),
        "edit.select_notes_after" => edit::select_notes_after(app),
        "edit.sync_parameters" => {
            app.preferences.sync_note_parameters = !app.preferences.sync_note_parameters;
        }
        "edit.unselect" => edit::clear(app),
        "edit.delete" => edit::delete(app),
        "edit.copy" => edit::copy(app, ctx),
        "edit.cut" => edit::cut(app, ctx),
        "edit.paste" => edit::paste(app, ctx),
        "view.time_tracks" => app.show_time_tracks = !app.show_time_tracks,
        "view.collapse_arrangement" => {
            app.view.arrangement_collapsed = !app.view.arrangement_collapsed;
        }
        "view.arrangement_first" => app.view.arrangement_first = !app.view.arrangement_first,
        "modify.insert_lyrics" => ui::fill_lyrics::open(app),
        "modify.shift_lyrics_right" | "modify.shift_lyrics_left" => {
            app.commit_lyric();
            app.editor.shift_lyrics(if id.ends_with("right") { 1 } else { -1 });
        }
        "modify.reset_phonemes" => {
            app.commit_lyric();
            app.editor.reset_phonemes();
        }
        "modify.reset_pitch" => {
            app.commit_lyric();
            app.editor.reset_pitch();
        }
        "modify.reset_timing" => {
            app.commit_lyric();
            app.editor.reset_timing_and_phonemes();
        }
        "modify.mute" => edit::toggle_mute(app),
        "modify.reset_detuned" => {
            app.commit_lyric();
            app.editor.reset_detuned_notes();
        }
        "modify.simplify_parameters" => ui::lanes::simplify_selected(app),
        "modify.create_anchors" => edit::create_anchor_points(app),
        "modify.trace_pitch" => ui::modify_dialogs::open_trace_pitch(app),
        "modify.snap_to_grid" => edit::snap_to_grid(app),
        "modify.smart_quantize" => ui::modify_dialogs::open_smart_quantize(app),
        "modify.remove_silences" => ui::modify_dialogs::open_remove_silences(app),
        "modify.transpose" => ui::modify_dialogs::open_transpose(app),
        "modify.semitone_up" => edit::transpose_semitones(app, 1),
        "modify.semitone_down" => edit::transpose_semitones(app, -1),
        "modify.octave_up" => edit::transpose(app, true),
        "modify.octave_down" => edit::transpose(app, false),
        "modify.merge_groups" => {
            app.commit_lyric();
            app.editor.merge_selected_groups();
        }
        "modify.unlink_group" => edit::unlink_groups(app),
        "modify.split_unison" => ui::unison_split::open(app),
        "auto.ornament" => ui::modify_dialogs::open_ornament(app),
        "retake.create" => ui::retakes::create(app, RetakeComponent::All),
        "retake.next" => ui::retakes::step(app, 1),
        "retake.previous" => ui::retakes::step(app, -1),
        "retake.prune" => ui::retakes::prune(app),
        "auto.extract_notes" => {
            if let Some(track) = app.target_audio_track() {
                app.open_extract_notes(track, ctx);
            }
        }
        "auto.detect_tempo" => {
            if let Some(track) = app.target_audio_track() {
                app.detect_track_tempo(track, ctx);
            }
        }
        "project.track.mute" => app.editor.toggle_current_track_mute(),
        "project.track.solo" => app.editor.toggle_current_track_solo(),
        "project.track.reset_mixer" => app.editor.reset_current_track_mixer(),
        "project.track.add_voice" => app.editor.add_track(),
        "project.track.add_instrument" => app.editor.add_instrument_track(),
        "project.track.previous" => {
            app.editor.go_to_adjacent_track(-1);
        }
        "project.track.next" => {
            app.editor.go_to_adjacent_track(1);
        }
        "project.group.insert" => app.editor.add_group(),
        "project.instrument.select" | "project.voice.select" => {
            app.view.open(Column::Voice);
            app.resource_picker_requested = true;
        }
        "project.voice.manage" => app.voice_manager = true,
        "project.voice.unload" => app.unload_voice(),
        "project.group.previous" => {
            app.editor.go_to_adjacent_group(-1);
        }
        "project.group.next" => {
            app.editor.go_to_adjacent_group(1);
        }
        "transport.play" => app.editor.transport.play(),
        "transport.record" => app.toggle_midi_recording(),
        "transport.pause" => {
            app.stop_midi_recording(true);
            app.editor.transport.pause();
        }
        "transport.stop" => {
            app.stop_midi_recording(true);
            app.editor.transport.stop();
        }
        "transport.loop" => {
            app.editor.transport.looping = !app.editor.transport.looping;
            app.preferences.looping = app.editor.transport.looping;
        }
        "transport.loop_selection" => {
            if app.editor.loop_over_selected_notes().is_some() {
                app.preferences.looping = true;
            }
        }
        "transport.metronome" => {
            let enabled = !app.synthesis.metronome_enabled();
            app.synthesis.set_metronome(enabled);
            app.preferences.metronome = enabled;
        }
        "transport.follow_playhead" => app.preferences.follow_playhead = !app.preferences.follow_playhead,
        "transport.seek_start" => app.editor.transport.position = 0,
        "transport.seek_end" => app.editor.transport.position = app.editor.project.end(),
        "transport.seek_measure" => ui::transport::seek_measure::open(app),
        "transport.playhead_forward" => {
            app.editor.move_playhead_measure(1);
        }
        "transport.playhead_backward" => {
            app.editor.move_playhead_measure(-1);
        }
        _ => {
            if let Some(index) = id.strip_prefix("file.recent/").and_then(|v| v.parse::<usize>().ok()) {
                if let Some(path) = app.preferences.recent_projects.get(index).cloned()
                    && path.exists()
                {
                    app.request_file(FileAction::OpenPath(path), ctx);
                }
            } else if let Some(format) = id.strip_prefix("file.export.vocals/") {
                if let Some(&(label, format, extension)) = rynthvx::project_import::vocals::FORMATS
                    .iter()
                    .find(|(_, id, _)| *id == format)
                {
                    app.export_vocals(label, format, extension);
                }
            } else if let Some(index) = id.strip_prefix("view.column/").and_then(|v| v.parse::<usize>().ok()) {
                if let Some(column) = Column::PANELS.get(index).copied() {
                    app.view.toggle(column);
                }
            } else if let Some(track) = id.strip_prefix("project.track.select/").and_then(|v| v.parse::<u64>().ok()) {
                app.editor.go_to_track(track);
            } else if let Some(ids) = id.strip_prefix("project.group.select/") {
                if let Some((track, reference)) = ids.split_once('/')
                    && let (Ok(track), Ok(reference)) = (track.parse(), reference.parse())
                {
                    app.editor.select_reference(track, reference);
                }
            } else if let Some(selection) = parse_voice_command(id) {
                app.select_voice(selection);
            } else if !ui::instruments::articulation::native_dispatch(app, id) {
                ui::scripts::native_dispatch(app, ctx, id);
            }
        }
    }
}

/// Poll native commands, then publish a new snapshot only when its JSON changed.
/// Non-iOS builds keep all of this type-checked but return before doing work.
pub(crate) fn update(app: &mut App, ctx: &Context) {
    if !cfg!(target_os = "ios") {
        return;
    }
    wake_context().lock().unwrap_or_else(|poison| poison.into_inner()).replace(ctx.clone());
    for _ in 0..32 {
        let Some(id) = native::take_command() else {
            break;
        };
        // Native menus are outside egui's modal input blocking. Apply the same
        // guard as keyboard shortcuts, and discard rather than defer stale
        // commands issued while a modal was open.
        if app.menu_commands_allowed(ctx) {
            dispatch(app, ctx, &id);
        }
    }
    let interactive = app.menu_commands_allowed(ctx);
    let json = serde_json::to_string(&snapshot(app, interactive))
        .expect("native menu snapshot must serialize");
    let mut previous = last_json().lock().unwrap_or_else(|poison| poison.into_inner());
    if previous.as_deref() != Some(json.as_str()) {
        native::set_json(&json);
        *previous = Some(json);
    }
}

pub(crate) fn native_active() -> bool {
    native::active()
}

fn inset_rect(full: Rect, insets: [f32; 4]) -> Rect {
    let [top, left, bottom, right] = insets.map(|value| {
        if value.is_finite() { value.max(0.0) } else { 0.0 }
    });
    let raw_min = full.min + vec2(left, top);
    let min = pos2(raw_min.x.min(full.right()), raw_min.y.min(full.bottom()));
    let max = pos2(
        (full.right() - right).max(min.x),
        (full.bottom() - bottom).max(min.y),
    );
    Rect::from_min_max(min, max)
}

/// The root egui Ui covers the full viewport. Paint that entire rectangle, but
/// use this safe rectangle for interactive layout on iOS.
pub(crate) fn layout_rect(full: Rect) -> Rect {
    #[cfg(target_os = "ios")]
    {
        inset_rect(full, native::safe_area_insets())
    }
    #[cfg(not(target_os = "ios"))]
    {
        inset_rect(full, [0.0; 4])
    }
}

fn wake_context() -> &'static Mutex<Option<Context>> {
    static CONTEXT: OnceLock<Mutex<Option<Context>>> = OnceLock::new();
    CONTEXT.get_or_init(|| Mutex::new(None))
}

fn last_json() -> &'static Mutex<Option<String>> {
    static JSON: OnceLock<Mutex<Option<String>>> = OnceLock::new();
    JSON.get_or_init(|| Mutex::new(None))
}

/// Called by Menu.m after a native command or the first successful menu build.
#[cfg(target_os = "ios")]
#[unsafe(no_mangle)]
pub extern "C" fn rynthvx_ios_menu_wake() {
    let context = wake_context().lock().unwrap_or_else(|poison| poison.into_inner()).clone();
    if let Some(context) = context {
        context.request_repaint();
    }
}

#[cfg(target_os = "ios")]
mod native {
    use std::ffi::{CStr, CString, c_char};

    unsafe extern "C" {
        fn rynthvx_ios_menu_set_json(json: *const c_char);
        fn rynthvx_ios_menu_active() -> bool;
        fn rynthvx_ios_menu_take_command() -> *mut c_char;
        fn rynthvx_ios_free_string(string: *mut c_char);
        fn rynthvx_ios_safe_area_insets(insets: *mut f64);
    }

    pub(super) fn active() -> bool {
        unsafe { rynthvx_ios_menu_active() }
    }

    pub(super) fn set_json(json: &str) {
        let json = CString::new(json).expect("serialized menu JSON cannot contain NUL");
        unsafe { rynthvx_ios_menu_set_json(json.as_ptr()) }
    }

    pub(super) fn take_command() -> Option<String> {
        let pointer = unsafe { rynthvx_ios_menu_take_command() };
        if pointer.is_null() {
            return None;
        }
        let command = unsafe { CStr::from_ptr(pointer) }.to_string_lossy().into_owned();
        unsafe { rynthvx_ios_free_string(pointer) }
        Some(command)
    }

    pub(super) fn safe_area_insets() -> [f32; 4] {
        let mut insets = [0.0; 4];
        unsafe { rynthvx_ios_safe_area_insets(insets.as_mut_ptr()) }
        insets.map(|value| value as f32)
    }
}

#[cfg(not(target_os = "ios"))]
mod native {
    pub(super) fn active() -> bool {
        false
    }

    pub(super) fn set_json(_json: &str) {}

    pub(super) fn take_command() -> Option<String> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn schema_serializes_actions_sections_and_submenus() {
        let snapshot = Snapshot {
            menus: vec![Menu::new(
                "file",
                "File",
                true,
                vec![
                    Node::action("file.new", "New", true),
                    Node::separator(),
                    Node::header("Section"),
                    Node::submenu(
                        "file.export",
                        "Export",
                        false,
                        vec![Node::check("file.export.midi", "MIDI", true, true)],
                    ),
                ],
            )],
        };
        assert_eq!(
            serde_json::to_value(snapshot).unwrap(),
            serde_json::json!({
                "menus": [{
                    "id": "file",
                    "title": "File",
                    "enabled": true,
                    "children": [
                        {"kind": "action", "id": "file.new", "title": "New", "enabled": true, "checked": false},
                        {"kind": "separator"},
                        {"kind": "header", "title": "Section"},
                        {"kind": "submenu", "id": "file.export", "title": "Export", "enabled": false, "children": [
                            {"kind": "action", "id": "file.export.midi", "title": "MIDI", "enabled": true, "checked": true}
                        ]}
                    ]
                }]
            })
        );
    }

    #[test]
    fn safe_rect_subtracts_all_insets_and_clamps_overflow() {
        let full = Rect::from_min_max(pos2(0.0, 0.0), pos2(800.0, 600.0));
        assert_eq!(
            inset_rect(full, [24.0, 10.0, 20.0, 12.0]),
            Rect::from_min_max(pos2(10.0, 24.0), pos2(788.0, 580.0))
        );
        assert_eq!(
            inset_rect(full, [700.0, 900.0, -4.0, f32::NAN]),
            Rect::from_min_max(pos2(800.0, 600.0), pos2(800.0, 600.0))
        );
    }

    #[test]
    fn voice_command_ids_round_trip_paths_and_revisions() {
        let selection = VoiceSelection {
            database_id: "vendor/product/with/slashes".into(),
            revision: "205b2".parse().unwrap(),
        };
        assert_eq!(parse_voice_command(&voice_command_id(&selection)), Some(selection));
        assert_eq!(parse_voice_command("project.voice/not-json"), None);
        assert_eq!(parse_voice_command("project.track.select/4"), None);
    }
}
