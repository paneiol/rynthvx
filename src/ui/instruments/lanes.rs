use crate::{app::App, model::Parameter, ui::{state::Lane, icons::Icon}};
use eframe::egui::*;
use serde::{Serialize,Deserialize};

#[derive(Clone,Copy,PartialEq,Eq,Serialize,Deserialize)]
pub enum Kind { Dynamics, Vibrato, Gain, Noise }
impl Kind {
    const ALL:[Self;4]=[Self::Dynamics,Self::Vibrato,Self::Gain,Self::Noise];
    pub fn label(self)->&'static str {crate::i18n::t(match self {
        Self::Dynamics=>"Dynamics",Self::Vibrato=>"Vibrato",Self::Gain=>"Gain",Self::Noise=>"Noise",
    })}
    fn parameter(self)->Option<Parameter> {match self {
        Self::Vibrato=>Some(Parameter::Vibrato),Self::Gain=>Some(Parameter::Loudness),
        Self::Noise=>Some(Parameter::Breathiness),Self::Dynamics=>None,
    }}
}
#[derive(Clone,Serialize,Deserialize)]
pub struct InstrumentLanes {
    pub open:Vec<Kind>,
    pub active:Option<Kind>,
    pub curve:Lane,
}
impl Default for InstrumentLanes {
    fn default()->Self {Self {open:vec![Kind::Dynamics],active:Some(Kind::Dynamics),
        curve:Lane {foreground:Parameter::Loudness,background:Parameter::Loudness,visible:false,..Lane::new()}}}
}
impl InstrumentLanes {
    pub fn valid(&self)->bool {
        self.open.len()<=4 && self.open.iter().enumerate().all(|(i,k)|!self.open[..i].contains(k))
            && self.active.is_none_or(|k|self.open.contains(&k))
            && self.curve.height.is_finite()&&(64.0..=600.0).contains(&self.curve.height)
            && self.curve.zoom.is_finite()&&(50.0..=200.0).contains(&self.curve.zoom)
    }
    fn select(&mut self,kind:Option<Kind>) {
        self.active=kind;
        self.curve.visible=kind.and_then(Kind::parameter).is_some();
        if let Some(p)=kind.and_then(Kind::parameter) {self.curve.foreground=p.clone();self.curve.background=p;}
    }
}
pub fn tabs(app:&mut App,ui:&mut Ui) {
    let mut choice=None;
    let mut close=None;
    ScrollArea::horizontal().id_salt("instrument-lane-tabs").show(ui,|ui|ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x=0.0;
        for &kind in &app.view.instrument_lanes.open {
            let active=app.view.instrument_lanes.active==Some(kind);
            let (response,closed)=crate::ui::lane_tabs::tab(ui,
                if kind==Kind::Dynamics {Icon::Dynamics}else{Icon::InstrumentAutomation},kind.label(),active,Some(kind as u64));
            if response.clicked(){choice=Some(if active {None}else{Some(kind)});}
            if closed{close=Some(kind);}
        }
        let add = crate::ui::lane_tabs::add_button(ui, app.view.instrument_lanes.open.len() < Kind::ALL.len());
        Popup::menu(&add).show(|ui| {
            for kind in Kind::ALL {
                if !app.view.instrument_lanes.open.contains(&kind) && ui.button(kind.label()).clicked() {
                    app.view.instrument_lanes.open.push(kind);
                    choice=Some(Some(kind));ui.close();
                }
            }
        });
    }));
    if let Some(kind)=close {
        app.view.instrument_lanes.open.retain(|k|*k!=kind);
        if app.view.instrument_lanes.active==Some(kind) {choice=Some(None);}
    }
    if let Some(choice)=choice {
        crate::ui::lanes::parameter_deactivate(app);
        app.view.instrument_lanes.select(choice);
    }
}
// Instrument X 1.1.0, 0x10a7af0 and 0x10b1e2f. Both pencil modes
// draw in the lower editor. Ctrl temporarily selects the pencil in Edit.
pub fn pencil_selected(app: &App) -> bool {
    use crate::ui::piano::Tool;
    matches!(app.piano_tool, Tool::NoteDraw | Tool::PitchDraw)
}

// Instrument X 0x108eb10 specifies the two 24-unit cursors and hotspots.
pub fn pencil_cursor(app: &App, ui: &Ui) {
    let Some(pos) = ui.ctx().pointer_hover_pos() else {
        return;
    };
    let erasing = app.piano_tool.erasing()
        || (pencil_selected(app) && ui.input(|i| i.pointer.secondary_down()));
    let (image, hotspot) = if erasing {
        (
            include_image!("../../../assets/icons/instrument-eraser-cursor.svg"),
            vec2(5.0, 15.0),
        )
    } else {
        (
            include_image!("../../../assets/icons/instrument-pencil-cursor.svg"),
            vec2(9.0, 16.0),
        )
    };
    let size = Vec2::splat(24.0);
    let cursor = Image::new(image).fit_to_exact_size(size);
    if let Ok(load::TexturePoll::Ready { texture }) = cursor.load_for_size(ui.ctx(), size) {
        ui.ctx().set_cursor_icon(CursorIcon::None);
        let layer = LayerId::new(Order::Tooltip, Id::new("instrument-pencil-cursor"));
        ui.ctx().layer_painter(layer).image(
            texture.id,
            Rect::from_min_size(pos - hotspot, size),
            Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0)),
            Color32::WHITE,
        );
    }
}

pub fn drawing(app: &App, ui: &Ui) -> bool {
    use crate::ui::piano::Gesture;
    app.piano_tool.erasing()
        || pencil_selected(app)
        || matches!(app.gesture, Some(Gesture::Dynamics(_) | Gesture::Curve(_)))
        || (app.gesture.is_none() && !app.editor.is_editing() && ui.input(|i| i.modifiers.ctrl))
}

pub fn show(app:&mut App,ui:&mut Ui) {
    app.view.instrument_lanes.select(app.view.instrument_lanes.active);
    match app.view.instrument_lanes.active {
        Some(Kind::Dynamics)=>super::dynamics::show(app,ui),
        Some(Kind::Vibrato|Kind::Gain|Kind::Noise)=>{
            let id=app.view.instrument_lanes.curve.id;
            crate::ui::lanes::show(app,ui,id);
        },
        None=>{},
    }
}
