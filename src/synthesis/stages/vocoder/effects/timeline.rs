use crate::synthesis::{parameters::{self,VoiceParameters,FrameParameters},score::{PreparedPhrase,PreparedAutomation,FRAME_SECONDS},voice::Result};
use super::super::excitation::ExcitationFrame;
use std::sync::Arc;
use crate::synthesis::voice::r3_config::Settings;

#[derive(Debug)]
struct Equalizers {
    harmonic: Vec<f32>,
    residual_voiced: Vec<f32>,
}

#[derive(Clone,Debug)]
pub struct EffectTimeline {
    voice:VoiceParameters,
    automation:Option<PreparedAutomation>,
    origin:f64,
    modes:Option<crate::synthesis::vocal_modes::VocalModeCoefficients>,
    first_frame:usize,
    sv1: bool,
    formant_scale: f32,
    eq: Option<Arc<Equalizers>>,
}
#[derive(Clone,Debug)]
pub struct FrameEffect {
    eq: Option<Arc<Equalizers>>,
    voiced: bool,
    pub frame:usize,
    pub parameters:FrameParameters,
    pub f0:f32,
    pub shape:f32,
}
impl EffectTimeline {
    pub fn new(phrase:&PreparedPhrase,origin:f64)->Self {
        Self{formant_scale:1.0,eq:None,voice:phrase.voice_parameters,automation:phrase.automation.clone(),origin,sv1:phrase.sv1_controls.is_some(),
            modes:phrase.mode_coefficients.clone(),first_frame:((origin-phrase.start_seconds)/FRAME_SECONDS).round().max(0.0) as usize}
    }
    pub(crate) fn configured(mut self, settings: &Settings) -> Self {
        self.formant_scale = settings.vocoder_formant_scale.unwrap_or(1.0);
        if settings.vocoder_eq_harmonic.is_some() || settings.vocoder_eq_residual_voiced.is_some() {
            self.eq = Some(Arc::new(Equalizers {
                harmonic: settings.vocoder_eq_harmonic.clone().unwrap_or_default(),
                residual_voiced: settings.vocoder_eq_residual_voiced.clone().unwrap_or_default(),
            }));
        }
        self
    }

    pub fn frame(&self,index:usize,excitation:ExcitationFrame,reference_shape:f32)->FrameEffect {
        let sample = if self.sv1 { parameters::sample_sv1 } else { parameters::sample };
        let mut parameters=sample(self.voice,self.automation.as_ref(),self.origin+index as f64*FRAME_SECONDS);
        if let Some(modes)=&self.modes {
            let normalizer=modes.normalization_at(self.first_frame+index);
            parameters.primary_gain/=normalizer;parameters.secondary_gain/=normalizer;
        }
        parameters.gender_ratio *= self.formant_scale;
        FrameEffect {eq:self.eq.clone(),voiced:excitation.voiced,frame:index,parameters,f0:excitation.f0_hz,shape:reference_shape}
    }
}
impl FrameEffect {
    pub(crate) fn apply(self,response:&mut [[f32;2]],noise:bool)->Result<()> {
        let count=response.len();let bins=count/2;
        let mut packed=vec![0.0;count];packed[0]=response[0][0];packed[1]=response[bins][0];
        for bin in 1..bins {packed[bin*2..bin*2+2].copy_from_slice(&response[bin]);}
        let p=self.parameters;
        #[cfg(feature="acoustic-diagnostic")]
        let observed=super::diagnostic::selected(self.frame,noise).then(||packed.clone());
        let eq = match self.eq.as_deref() {
            Some(eq) if !noise => eq.harmonic.as_slice(),
            Some(eq) if self.voiced => eq.residual_voiced.as_slice(),
            _ => &[],
        };
        super::response_with_eq(&mut packed,self.f0,p.gender_ratio,
            (!noise).then(||[self.shape,super::changed_shape(self.shape,p.shape_control)]),
            noise.then(||[((f64::from(p.secondary_gain)+0.1)/(f64::from(p.primary_gain)+0.1)) as f32,p.secondary_gain]),eq)?;
        #[cfg(feature="acoustic-diagnostic")]
        if let Some(input)=observed {super::diagnostic::capture(self,noise,input,&packed);}
        if !noise {for value in &mut packed {*value*=p.primary_gain;}}
        response[0]=[packed[0],0.0];response[bins]=[packed[1],0.0];
        for bin in 1..bins {response[bin]=[packed[bin*2],packed[bin*2+1]];}
        Ok(())
    }
}
