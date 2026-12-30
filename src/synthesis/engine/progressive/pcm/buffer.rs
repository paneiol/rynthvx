use super::{Clock, PcmComponents, Result, VoiceError};
use std::ops::Range;

#[derive(Default)]
pub(super) struct Buffer {
    origin: i64,
    offset: usize,
    samples: [Vec<f32>; 2],
    received_end: Option<i64>,
}

impl Buffer {
    pub fn append(&mut self, pcm: &PcmComponents) -> Result<()> {
        if pcm.primary.is_empty() {
            if !pcm.secondary.is_empty() || !pcm.start_seconds.is_finite() {
                return Err(VoiceError::new("Invalid empty progressive vocoder chunk"));
            }

            return Ok(());
        }
        let clock = Clock::new(pcm.start_seconds, pcm.primary.len())?;
        if pcm.primary.len() != pcm.secondary.len()
            || pcm
                .primary
                .iter()
                .chain(pcm.secondary.iter())
                .any(|v| !v.is_finite())
            || self.received_end.is_some_and(|end| end != clock.origin)
        {
            return Err(VoiceError::new(
                "Progressive vocoder chunks are not finite and contiguous",
            ));
        }
        if self.received_end.is_none() {
            self.origin = clock.origin;
        }
        self.samples[0].extend_from_slice(&pcm.primary);
        self.samples[1].extend_from_slice(&pcm.secondary);
        self.received_end = Some(clock.end);
        Ok(())
    }

    pub fn received_end(&self) -> Option<i64> {
        self.received_end
    }

    pub fn end(&self) -> i64 {
        self.origin + self.samples[0].len() as i64
    }

    pub fn slices(&self, range: Range<i64>) -> Option<[&[f32]; 2]> {
        if range.start < self.origin + self.offset as i64
            || range.end > self.end()
            || range.start >= range.end
        {
            return None;
        }
        let range = (range.start - self.origin) as usize..(range.end - self.origin) as usize;
        Some([&self.samples[0][range.clone()], &self.samples[1][range]])
    }

    pub fn discard_before(&mut self, sample: i64) {
        self.offset = sample
            .saturating_sub(self.origin)
            .clamp(self.offset as i64, self.samples[0].len() as i64) as usize;
        // Avoid repeatedly shifting a large remaining buffer. Retained
        // discarded samples are bounded by the live suffix (or 48000).
        if self.offset >= 48_000 && self.offset >= self.samples[0].len() / 2 {
            for channel in &mut self.samples {
                channel.drain(..self.offset);
            }
            self.origin += self.offset as i64;
            self.offset = 0;
        }
    }

    pub fn natural_padding(&mut self, final_sample: i64, required_end: i64) -> Result<()> {
        if self.received_end != Some(final_sample) {
            return Err(VoiceError::new(
                "Silent context requires the verified natural model end",
            ));
        }
        if required_end > self.end() {
            let length = required_end
                .checked_sub(self.origin)
                .and_then(|length| usize::try_from(length).ok())
                .ok_or_else(|| VoiceError::new("Natural PCM padding size overflow"))?;
            // Reserve both channels before altering either logical length.
            for channel in &mut self.samples {
                channel
                    .try_reserve(length - channel.len())
                    .map_err(|_| VoiceError::new("Natural PCM padding allocation failed"))?;
            }
            for channel in &mut self.samples {
                channel.resize(length, 0.0);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discard_extreme_position_without_integer_overflow() {
        let mut buffer = Buffer {
            origin: -100,
            samples: [vec![1.0; 8], vec![2.0; 8]],
            ..Buffer::default()
        };
        buffer.discard_before(i64::MAX);
        assert_eq!(buffer.offset, 8);
        assert!(buffer.slices(-100..-99).is_none());
    }

    #[test]
    fn compaction_preserves_remaining_samples_and_clock() {
        let mut buffer = Buffer {
            origin: 100,
            samples: [vec![1.0; 200_000], vec![2.0; 200_000]],
            received_end: Some(200_100),
            ..Buffer::default()
        };
        buffer.discard_before(48_100);
        assert_eq!(buffer.origin, 100);
        assert!(buffer.slices(48_099..48_100).is_none());
        buffer.discard_before(100_100);
        assert_eq!(buffer.origin, 100_100);
        assert_eq!(buffer.offset, 0);
        assert_eq!(buffer.end(), 200_100);
        assert_eq!(buffer.received_end(), Some(200_100));
        assert_eq!(
            buffer.slices(100_100..100_101),
            Some([&[1.0][..], &[2.0][..]])
        );
    }

    #[test]
    fn reject_padding_distance_overflow() {
        let mut buffer = Buffer {
            origin: -100,
            received_end: Some(-100),
            ..Buffer::default()
        };
        assert!(buffer.natural_padding(-100, i64::MAX).is_err());
        assert!(buffer.samples.iter().all(Vec::is_empty));
    }
}
