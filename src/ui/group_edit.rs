use crate::{app::App, editor::GroupEdit, model::*};
use std::collections::BTreeSet;
use eframe::egui::*;

pub struct GroupGesture {
    members: Vec<(usize, GroupRef)>,
    pub origin: Pos2,
    pub kind: GroupEdit,
    pub beat_width: f32,
    pub arrangement: bool,
    anchor: i64,
    protected: Vec<EntityId>,
    baselines: Vec<(EntityId, GroupRef, Vec<GroupRef>)>,
}
pub fn start(
    app: &mut App,
    original: &GroupRef,
    track: EntityId,
    origin: Pos2,
    kind: GroupEdit,
    beat_width: f32,
    arrangement: bool,
    modifiers: Modifiers,
) {
    app.commit_lyric();
    let duplicating = arrangement && matches!(kind, GroupEdit::Move) && modifiers.alt && !modifiers.command;
    let mut ids = if arrangement && app.editor.group_focus {
        app.editor.group_targets(track, original.id)
    } else {
        vec![original.id]
    };
    ids.retain(|id| *id != original.id && app.editor.is_editable_group(*id));
    ids.push(original.id);
    if arrangement && ids.len() == 1 {
        app.editor.select_group_clipboard(track, original.id, false);
    } else {
        app.editor.select_reference(track, original.id);
        app.editor.group_focus = arrangement;
    }
    app.editor.begin(match kind {
        GroupEdit::Move => crate::i18n::t("Move the group"),
        _ => crate::i18n::t("Adjust Note Group Range"),
    });
    // Prepare all track-owned groups before taking the drag snapshot.
    // The grabbed group is last so it remains the active reference.
    let mut prepared = Vec::new();
    let mut anchor = original.blick_absolute_begin;
    for id in ids {
        let Some(mut member) = app.editor.prepare_group_edit(id) else {
            app.editor.cancel();
            return;
        };
        let Some(row) = app.editor.project.tracks.iter()
            .position(|track| track.groups.iter().any(|group| group.id == id))
        else {
            app.editor.cancel();
            return;
        };
        member.blick_absolute_end = app.editor.reference_end(&member);
        if id == original.id && matches!(kind, GroupEdit::Right) {
            anchor = member.blick_absolute_end;
        }
        prepared.push((row, member));
    }
    let originals: Vec<EntityId> = prepared.iter().map(|(_, member)| member.id).collect();
    let mut members = prepared;
    if duplicating {
        let mut copies = Vec::new();
        let mut selected = BTreeSet::new();
        for (row, member) in &members {
            let mut copy = member.clone();
            copy.renew_identity();
            let track_id = app.editor.project.tracks[*row].id;
            app.editor.project.tracks[*row].groups.push(copy.clone());
            selected.insert((track_id, copy.id));
            copies.push((*row, copy));
        }
        app.editor.selected_groups = selected;
        if let Some((row, copy)) = copies.last() {
            let track_id = app.editor.project.tracks[*row].id;
            app.editor.track = track_id;
            app.editor.track_anchor = track_id;
            app.editor.reference = Some(copy.id);
            app.editor.group_anchor = Some((track_id, copy.id));
        }
        app.editor.group_focus = arrangement;
        app.editor.track_focus = false;
        members = copies;
    }
    let mut protected = originals;
    protected.extend(members.iter().map(|(_, member)| member.id));
    app.group_gesture = Some(GroupGesture {
        members,
        origin,
        kind,
        beat_width,
        arrangement,
        anchor,
        protected,
        baselines: app.editor.project.tracks.iter()
            .map(|track| (track.id, track.main_ref.clone(), track.groups.clone()))
            .collect(),
    });
}
pub fn update(app: &mut App, ctx: &Context, target_track: Option<EntityId>) {
    let Some(drag) = &app.group_gesture else {
        return;
    };
    let Some(pointer) = ctx.input(|i| i.pointer.interact_pos()) else {
        return;
    };
    let raw = ticks((pointer.x - drag.origin.x) as f64 / drag.beat_width as f64);
    let anchor = drag.anchor;
    let modifiers = ctx.input(|i| i.modifiers);
    let snapping = app.view.snap && !(modifiers.command && modifiers.alt);
    let mut delta = if snapping {
        ticks(app.view.snap_beat(beats(anchor.saturating_add(raw)))) - anchor
    } else {
        raw
    };
    let tracks = &app.editor.project.tracks;
    if tracks.len() != drag.baselines.len()
        || tracks.iter().zip(&drag.baselines).any(|(track, baseline)| track.id != baseline.0)
    {
        app.editor.cancel();
        app.group_gesture = None;
        return;
    }
    let mut offset = 0;
    if matches!(drag.kind, GroupEdit::Move)
        && let Some(target) = target_track
        && let Some(row) = tracks.iter().position(|track| track.id == target)
        && let Some((source, _)) = drag.members.last()
    {
        let shift = row as isize - *source as isize;
        if drag.members.iter().all(|(index, _)| {
            index.checked_add_signed(shift).and_then(|index| tracks.get(index))
                .is_some_and(|track| !track.is_instrumental())
        }) {
            offset = shift;
        }
    }
    let minimum = if snapping {
        ticks(app.view.step())
    } else {
        ticks(0.01)
    };
    for (track, (_, main, baseline)) in app.editor.project.tracks.iter_mut().zip(&drag.baselines) {
        track.groups.clone_from(baseline);
        track.main_ref.clone_from(main);
    }
    let prevent_overlap = match drag.kind {
        GroupEdit::Move => app.preferences.editor.prevent_group_overlap_drag,
        _ => app.preferences.editor.prevent_group_overlap_resize,
    };
    for (_, member) in &drag.members {
        let begin = member.blick_absolute_begin;
        let length = member.blick_absolute_end - begin;
        delta = match drag.kind {
            GroupEdit::Move => delta.max(-begin),
            GroupEdit::Left => delta.clamp(-begin, (length - minimum).max(0)),
            GroupEdit::Right => delta.max((minimum - length).min(0)),
        };
    }
    for (row, member) in &drag.members {
        let target_row = row.checked_add_signed(offset).unwrap();
        let target = drag.baselines[target_row].0;
        app.editor.edit_group(member, target, drag.kind, delta, minimum);
    }
    if prevent_overlap {
        for (row, member) in &drag.members {
            let track = &mut app.editor.project.tracks[row.checked_add_signed(offset).unwrap()];
            crate::editor::group_overlap::resolve(track, member.id, minimum, &drag.protected);
        }
    }
    if drag.arrangement {
        app.editor.selected_tracks = app.editor.selected_groups.iter().map(|(track, _)| *track).collect();
        app.editor.track_anchor = app.editor.track;
    }
}
pub fn finish(app: &mut App) {
    app.editor.finish();
    app.group_gesture = None;
}
pub fn context_menu(
    app: &mut App,
    ui: &mut Ui,
    track_id: EntityId,
    reference: &GroupRef,
    split_at: Option<i64>,
) {
    let menu_item = super::chrome::item;
    let targets = app.editor.group_targets(track_id, reference.id);
    let editable = targets.iter().all(|id| app.editor.is_editable_group(*id));
    let can_split =
        targets.len() == 1 && split_at.is_some_and(|at| app.editor.can_split_group(reference.id, at));
    let can_merge = app.editor.can_merge_groups();
    let can_unlink = targets
        .iter()
        .any(|id| app.editor.is_editable_group(*id) && app.editor.is_group_linked(*id));
    let all_muted = app.editor.groups_muted(&targets);

    if menu_item(ui, crate::i18n::t("Split Group"), "", can_split)
        && let Some(at) = split_at
    {
        app.commit_lyric();
        app.editor.split_group(reference.id, at);
    }
    if menu_item(ui, crate::i18n::t("Merge Groups"), "", can_merge) {
        app.commit_lyric();
        app.editor.merge_selected_groups();
    }
    if menu_item(ui, crate::i18n::t("Unlink Group"), "", can_unlink) {
        app.commit_lyric();
        app.editor.unlink_groups(&targets);
    }
    let mute_label = if all_muted { "Unmute Group" } else { "Mute Group" };
    if menu_item(ui, crate::i18n::t(mute_label), "Ctrl+M", !targets.is_empty()) {
        app.commit_lyric();
        app.editor.toggle_group_mute(&targets);
    }

    ui.separator();
    let ctx = ui.ctx().clone();
    if menu_item(ui, crate::i18n::t("Copy"), "Ctrl+C", !targets.is_empty()) {
        app.editor.group_focus = true;
        super::chrome::edit::copy(app, &ctx);
    }
    if menu_item(ui, crate::i18n::t("Cut"), "Ctrl+X", editable) {
        app.editor.group_focus = true;
        super::chrome::edit::cut(app, &ctx);
    }
    if menu_item(ui, crate::i18n::t("Paste"), "Ctrl+V", super::chrome::edit::can_paste_note_menu(app)) {
        super::chrome::edit::request_note_paste_at(app, &ctx, track_id,
            split_at.unwrap_or(app.editor.transport.position),
            crate::editor::NotePasteTarget::Group(reference.id));
    }
    if menu_item(ui, crate::i18n::t("Delete Selection"), crate::ui::shortcuts::delete_label(), editable) {
        app.editor.group_focus = true;
        super::chrome::edit::delete(app);
    }

    ui.separator();
    let can_paste_preset = app.copied_voice_preset.is_some() && !targets.is_empty();
    if menu_item(ui, crate::i18n::t("Paste Voice Preset"), "", can_paste_preset)
        && let Some(preset) = app.copied_voice_preset.clone()
    {
        app.commit_lyric();
        app.editor.paste_voice_preset(&targets, &preset);
    }

    ui.menu_button(crate::i18n::t("Set Voice"), |ui| {
        let inherits_all = targets.iter().all(|id| {
            app.editor.reference_by_id(*id).is_some_and(|(_, r)| {
                r.database.as_object().is_none_or(serde_json::Map::is_empty)
            })
        });
        let inherit_label = if inherits_all {
            format!("✓ {}", crate::i18n::t("(inherit track defaults)"))
        } else {
            crate::i18n::t("(inherit track defaults)").to_owned()
        };
        if ui.button(inherit_label).clicked() {
            app.commit_lyric();
            app.editor.set_group_voice(&targets, None);
            app.request_language_detection();
            ui.close();
        }
        ui.separator();
        let entries: Vec<_> = {
            let catalog = app.synthesis.library.catalog();
            super::voice_library::selector::representative_entries(catalog, None, true)
                .into_iter()
                .filter_map(|entry| {
                    let family = entry.family?;
                    Some((
                        entry.database_id.clone(),
                        entry.display_name.clone(),
                        entry.localized_display_name().to_owned(),
                        entry.revision,
                        family,
                    ))
                })
                .collect()
        };
        if app.synthesis.library.is_scanning() && entries.is_empty() {
            ui.add_enabled(false, Button::new(crate::i18n::t("Loading voice...")));
        } else if entries.is_empty() {
            ui.add_enabled(false, Button::new(crate::i18n::t("No available voice was found")));
        } else {
            let active_id = (!inherits_all && targets.len() == 1)
                .then(|| {
                    app.editor.reference_by_id(reference.id).and_then(|(_, r)| {
                        r.database
                            .get("databaseId")
                            .and_then(serde_json::Value::as_str)
                            .map(str::to_owned)
                    })
                })
                .flatten();
            for (database_id, display_name, localized_name, revision, family) in entries {
                let is_selected = active_id.as_deref() == Some(database_id.as_str());
                let text = if is_selected {
                    format!("✓ {localized_name}")
                } else {
                    localized_name
                };
                if ui.button(text).clicked() {
                    app.commit_lyric();
                    app.editor.set_group_voice(
                        &targets,
                        Some((&database_id, &display_name, revision, family)),
                    );
                    app.request_language_detection();
                    ui.close();
                }
            }
        }
    });

}
