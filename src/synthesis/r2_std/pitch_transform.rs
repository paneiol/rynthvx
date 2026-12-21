// SPDX-License-Identifier: MIT
use super::{DecodedFrame, Error, Result, StdBank, archive::Reader};
use std::collections::HashMap;
#[derive(Clone)]
struct Component {
    lower: f32,
    upper: f32,
    weights: Vec<f32>,
    means: Vec<f32>,
    variance: Vec<f32>,
    normalizer: Vec<f32>,
    scalar: Vec<f32>,
    vt: Vec<f32>,
    nm: Vec<f32>,
}
struct Model {
    base: Component,
    learned: Vec<Component>,
    entries: Vec<(Option<usize>, f32)>,
}
struct Delta {
    vt: Vec<f32>,
    nm: Vec<f32>,
    rd: f32,
}
pub(super) struct PitchTransform(HashMap<Vec<u8>, Model>, f32);
impl PitchTransform {
    pub fn open(bank: &StdBank) -> Result<Self> {
        let declarations = bank.configuration.optional_strings("pt_model")?;
        if declarations.len() % 2 != 0 {
            return Err(Error::Format("directory pitch-model pairs"));
        }
        let mut models = HashMap::new();
        for pair in declarations.as_chunks::<2>().0 {
            if pair.iter().any(|v| v.is_empty() || v.contains(&0)) || models.contains_key(&pair[0])
            {
                return Err(Error::Format("directory pitch-model identity"));
            }
            let mut reader = Reader::new(bank.archive.named(&pair[1])?);
            let count = count(&mut reader)?;
            if reader.f32()? != 1.0 {
                return Err(Error::Unsupported("pitch model version"));
            }
            let base = Component::read(&mut reader, false)?;
            let mut learned = Vec::new();
            for _ in 0..count {
                learned.push(Component::read(&mut reader, true)?);
            }
            reader.end()?;
            let entries = selector(&learned)?;
            models.insert(
                pair[0].clone(),
                Model {
                    base,
                    learned,
                    entries,
                },
            );
        }
        Ok(Self(
            models,
            if bank.profile.encoder_only {
                22050.0
            } else {
                24000.0
            },
        ))
    }
    pub fn apply(
        &self,
        directory: &[u8],
        sp: &mut [f32; 64],
        pitch_hz: f32,
        frame: &mut DecodedFrame,
    ) -> Result<()> {
        let Some(model) = self.0.get(directory) else {
            return Ok(());
        };
        if sp.iter().any(|v| !v.is_finite()) || !pitch_hz.is_finite() {
            return Err(Error::Format("pitch transform input"));
        }
        let delta = model.evaluate(sp, pitch_hz)?;
        let source = if frame.vocal_tract_db.is_empty() {
            &delta.nm
        } else {
            &delta.vt
        };
        let low = super::decoder::fast_log(50.0 * f32::from_bits(0x3abb3ee7) + 1.0);
        let high = super::decoder::fast_log(self.1 * f32::from_bits(0x3abb3ee7) + 1.0);
        for (i, spectral_value) in sp.iter_mut().enumerate().take(64) {
            let hz = ((((i as f32) * (1.0 / 64.0)) * (high - low) + low).exp2() - 1.0) * 700.0;
            (*spectral_value) += (f64::from(super::spectrum::dense(source, self.1, hz))
                * f64::from_bits(0x3fbd7a786c22680a)) as f32;
        }
        let old_psd=frame.noise_wave.as_ref().map(|_|frame.noise_psd_db);
        for i in 0..256 {
            frame.noise_psd_db[i] += delta.nm[i];
        }
        if let (Some(key),Some(old))=(&mut frame.noise_wave,old_psd) {
            key.adjust_psd(&old,&frame.noise_psd_db)?;
        }
        if !frame.vocal_tract_db.is_empty() {
            let angle = f64::from((frame.rd - 1.5) * f32::from_bits(0x3eaaaaab))
                * f64::from_bits(0x40069e9565708efc);
            let input = angle.tan() as f32 + delta.rd;
            frame.rd = (f64::from(input).atan() * f64::from_bits(0x3ff0f9fdb0d2d1c3) + 1.5) as f32;
            frame.rd = frame.rd.clamp(f32::from_bits(0x3ca3d70a), 3.0);
            for (value, delta) in frame.vocal_tract_db.iter_mut().zip(delta.vt) {
                *value += delta;
            }
        }
        if !frame.rd.is_finite()
            || frame
                .vocal_tract_db
                .iter()
                .chain(&frame.noise_psd_db)
                .any(|x| !x.is_finite())
        {
            return Err(Error::Format("pitch transform publication"));
        }
        Ok(())
    }
}
impl Model {
    fn evaluate(&self, sp: &[f32; 64], pitch: f32) -> Result<Delta> {
        if self.learned.is_empty() {
            return Ok(Delta {
                vt: self.base.vt.clone(),
                nm: self.base.nm.clone(),
                rd: self.base.scalar[0],
            });
        }
        let mut upper = 0;
        while upper < self.entries.len() && pitch > self.entries[upper].1 {
            upper += 1;
        }
        let lo = upper.saturating_sub(1);
        let hi = upper.min(self.entries.len() - 1);
        let entry = |index: usize| -> Result<Delta> {
            match self.entries[index].0 {
                None => Ok(Delta {
                    vt: vec![0.0; 1025],
                    nm: vec![0.0; 256],
                    rd: 0.0,
                }),
                Some(i) => self.learned[i].evaluate(sp),
            }
        };
        let left = entry(lo)?;
        let right = entry(hi)?;
        let weight = (f64::from(pitch - self.entries[lo].1)
            / (f64::from(self.entries[hi].1 - self.entries[lo].1)
                + f64::from_bits(0x3ee4f8b588e368f1))) as f32;
        let weight = weight.clamp(0.0, 1.0);
        let other = 1.0 - weight;
        Ok(Delta {
            vt: (0..1025)
                .map(|i| self.base.vt[i] + (weight * right.vt[i] + other * left.vt[i]))
                .collect(),
            nm: (0..256)
                .map(|i| self.base.nm[i] + (weight * right.nm[i] + other * left.nm[i]))
                .collect(),
            rd: self.base.scalar[0] + (right.rd * weight + left.rd * other),
        })
    }
}
impl Component {
    fn read(reader: &mut Reader<'_>, learned: bool) -> Result<Self> {
        if learned && (count(reader)? != 8 || count(reader)? != 64) {
            return Err(Error::Unsupported("pitch density 8x64"));
        }
        let weights = if learned {
            array(reader, 8, true)?
        } else {
            Vec::new()
        };
        let means = if learned {
            array(reader, 512, false)?
        } else {
            Vec::new()
        };
        let variance = if learned {
            array(reader, 512, true)?
        } else {
            Vec::new()
        };
        if count(reader)? != 1025 || count(reader)? != 256 {
            return Err(Error::Unsupported("pitch physical output geometry"));
        }
        let lower = reader.f32()?;
        let upper = reader.f32()?;
        if !lower.is_finite() || !upper.is_finite() {
            return Err(Error::Format("pitch component bounds"));
        }
        let n = if learned { 8 } else { 1 };
        let scalar = array(reader, n, false)?;
        let vt = array(reader, n * 1025, false)?;
        let nm = array(reader, n * 256, false)?;
        let mut normalizer = vec![0.0; if learned { 8 } else { 0 }];
        for k in 0..normalizer.len() {
            for j in 0..64 {
                let value = f64::from(variance[k * 64 + j]);
                normalizer[k] = (f64::from(normalizer[k])
                    - ((value + value) * std::f64::consts::PI).ln())
                    as f32;
            }
        }
        Ok(Self {
            lower,
            upper,
            weights,
            means,
            variance,
            normalizer,
            scalar,
            vt,
            nm,
        })
    }
    fn evaluate(&self, sp: &[f32; 64]) -> Result<Delta> {
        let mut logits = [0.0f32; 8];
        for (k, logit) in logits.iter_mut().enumerate() {
            let mut total = 0.0f32;
            for (j, spectral_value) in sp.iter().enumerate().take(64) {
                let d = (*spectral_value) - self.means[k * 64 + j];
                let term = d * d / self.variance[k * 64 + j];
                total += term;
            }
            let density = (f64::from(self.normalizer[k]) * 0.5 - f64::from(total) * 0.5) as f32;
            (*logit) = (f64::from(density) * f64::from(1.0f32 / 64.0)
                + f64::from(self.weights[k].ln())) as f32;
        }
        let mut maximum = f32::from_bits(0xccbebc20);
        for &v in &logits {
            if v > maximum {
                maximum = v;
            }
        }
        let mut gamma = logits.map(|x| (x - maximum).exp());
        let mut sum = 0.0;
        for v in gamma {
            sum += v;
        }
        if !sum.is_finite() || sum <= 0.0 {
            return Err(Error::Format("pitch GMM responsibility sum"));
        }
        let inverse = 1.0 / sum;
        for x in &mut gamma {
            *x *= inverse;
        }
        let mut result = Delta {
            vt: vec![0.0; 1025],
            nm: vec![0.0; 256],
            rd: 0.0,
        };
        for (k, weight) in gamma.iter().enumerate() {
            let w = *weight;
            if f64::from(w) < f64::from_bits(0x3f50624dd2f1a9fc) {
                continue;
            }
            for i in 0..256 {
                result.nm[i] += w * self.nm[k * 256 + i];
            }
            for i in 0..1025 {
                result.vt[i] += self.vt[k * 1025 + i] * w;
            }
            result.rd += self.scalar[k] * w;
        }
        if !result.rd.is_finite() || result.vt.iter().chain(&result.nm).any(|x| !x.is_finite()) {
            return Err(Error::Format("nonfinite pitch GMM output"));
        }
        Ok(result)
    }
}
/// The selector is piecewise linear in pitch: each learned component supplies the
/// timbre delta at its `upper` frequency, and the components' `lower` frequency
/// (the model's own pitch) supplies a zero delta. Components are not stored in
/// pitch order, so sort the selector entries by frequency.
fn selector(learned: &[Component]) -> Result<Vec<(Option<usize>, f32)>> {
    if learned.is_empty() {
        return Ok(Vec::new());
    }
    let anchor = learned
        .iter()
        .map(|component| component.lower)
        .find(|lower| *lower != 0.0)
        .unwrap_or(0.0);
    let mut entries: Vec<_> = learned
        .iter()
        .enumerate()
        .map(|(index, component)| (Some(index), component.upper))
        .chain([(None, anchor)])
        .collect();
    entries.sort_by(|left, right| left.1.total_cmp(&right.1));
    if entries.windows(2).any(|pair| pair[1].1 <= pair[0].1) {
        return Err(Error::Format("pitch selector order"));
    }
    Ok(entries)
}
fn count(reader: &mut Reader<'_>) -> Result<usize> {
    let x = reader.f32()?;
    if x.is_finite() && (0.0..2147483648.0).contains(&x) && (x as usize) as f32 == x {
        Ok(x as usize)
    } else {
        Err(Error::Format("integral model extent"))
    }
}
fn array(reader: &mut Reader<'_>, count: usize, positive: bool) -> Result<Vec<f32>> {
    if count > reader.remaining() / 4 {
        return Err(Error::Format("truncated pitch model"));
    }
    let mut out = Vec::with_capacity(count);
    for _ in 0..count {
        let x = reader.f32()?;
        if !x.is_finite() || positive && (!x.is_normal() || x <= 0.0) {
            return Err(Error::Format("pitch model numeric domain"));
        }
        out.push(x);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    // Anchor pitches of a four-anchor bank (G3, C4, E4, A4).
    const G3: f32 = 195.6629;
    const C4: f32 = 261.3572;
    const E4: f32 = 329.1263;
    const A4: f32 = 439.4310;

    fn base(lower: f32, vt: f32, nm: f32, rd: f32) -> Component {
        Component {
            lower,
            upper: 1.0,
            weights: Vec::new(),
            means: Vec::new(),
            variance: Vec::new(),
            normalizer: Vec::new(),
            scalar: vec![rd],
            vt: vec![vt; 1025],
            nm: vec![nm; 256],
        }
    }
    fn learned(lower: f32, upper: f32, vt: f32, nm: f32, rd: f32) -> Component {
        let normalizer = -(64.0 * (2.0 * std::f64::consts::PI).ln()) as f32;
        Component {
            lower,
            upper,
            weights: vec![0.125; 8],
            means: vec![0.0; 512],
            variance: vec![1.0; 512],
            normalizer: vec![normalizer; 8],
            scalar: vec![rd; 8],
            vt: vec![vt; 8 * 1025],
            nm: vec![nm; 8 * 256],
        }
    }

    #[test]
    fn selector_sorts_three_anchor_components_by_upper_bound() {
        // Layout of a v100 four-anchor bank: the C4 model's learned components
        // are stored for E4, A4 and G3, with C4 (the model's own pitch) as the
        // zero-delta anchor.
        let components = [
            learned(C4, E4, 10.0, 20.0, 0.5),
            learned(C4, A4, 30.0, 40.0, 0.6),
            learned(C4, G3, 50.0, 60.0, 0.7),
        ];
        let entries = selector(&components).unwrap();
        assert_eq!(
            entries,
            vec![(Some(2), G3), (None, C4), (Some(0), E4), (Some(1), A4)]
        );
    }

    #[test]
    fn selector_keeps_two_component_layout() {
        let components = [
            learned(C4, E4, 1.0, 1.0, 0.1),
            learned(C4, A4, 1.0, 1.0, 0.1),
        ];
        let entries = selector(&components).unwrap();
        assert_eq!(entries, vec![(None, C4), (Some(0), E4), (Some(1), A4)]);
    }

    #[test]
    fn selector_rejects_duplicate_bounds() {
        let components = [
            learned(C4, E4, 1.0, 1.0, 0.1),
            learned(C4, E4, 1.0, 1.0, 0.1),
        ];
        assert!(matches!(selector(&components), Err(Error::Format(_))));
    }

    #[test]
    fn selector_is_empty_without_learned_components() {
        assert!(selector(&[]).unwrap().is_empty());
    }

    #[test]
    fn evaluate_interpolates_three_component_model_by_pitch() {
        let learned_components = [
            learned(C4, E4, 10.0, 20.0, 0.5),
            learned(C4, A4, 30.0, 40.0, 0.6),
            learned(C4, G3, 50.0, 60.0, 0.7),
        ];
        let model = Model {
            base: base(C4, 1.0, 2.0, 0.1),
            entries: selector(&learned_components).unwrap(),
            learned: learned_components.to_vec(),
        };
        let sp = [0.0f32; 64];
        let at = |pitch: f32| {
            let delta = model.evaluate(&sp, pitch).unwrap();
            (delta.vt[0], delta.nm[0], delta.rd)
        };
        let close = |actual: (f32, f32, f32), expected: (f32, f32, f32)| {
            assert!(
                (actual.0 - expected.0).abs() < 0.001
                    && (actual.1 - expected.1).abs() < 0.001
                    && (actual.2 - expected.2).abs() < 0.001,
                "actual {actual:?}, expected {expected:?}"
            );
        };

        close(at(C4), (1.0, 2.0, 0.1));
        close(at(G3), (51.0, 62.0, 0.8));
        close(at(E4), (11.0, 22.0, 0.6));
        close(at(A4), (31.0, 42.0, 0.7));
        close(at(100.0), (51.0, 62.0, 0.8));
        close(at((C4 + E4) * 0.5), (6.0, 12.0, 0.35));
    }
}
