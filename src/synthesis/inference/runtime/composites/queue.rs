use crate::synthesis::{
    inference::Sequence,
    voice::{Result, VoiceError},
};

#[derive(Clone, Default)]
pub(super) struct FrameQueue {
    channels: usize,
    values: Vec<f32>,
    consumed: usize,
}

impl FrameQueue {
    pub(super) fn new(channels: usize) -> Self {
        Self {
            channels,
            ..Self::default()
        }
    }

    pub(super) fn frames(&self) -> usize {
        (self.values.len() - self.consumed)
            .checked_div(self.channels)
            .unwrap_or(0)
    }

    pub(super) fn check_width(&mut self, sequence: &Sequence) -> Result<()> {
        sequence.validate()?;

        if self.channels == 0 {
            self.channels = sequence.channels;
        }
        if self.channels != sequence.channels {
            return Err(VoiceError::new("Composite queue channel width changed"));
        }
        Ok(())
    }

    pub(super) fn push(&mut self, sequence: &Sequence) -> Result<()> {
        self.check_width(sequence)?;
        self.append(sequence)
    }

    fn append(&mut self, sequence: &Sequence) -> Result<()> {
        self.values
            .len()
            .checked_add(sequence.values.len())
            .ok_or_else(|| VoiceError::new("Composite queue size overflows"))?;
        if self.consumed > 0 && self.consumed >= self.values.len() / 2 {
            self.values.drain(..self.consumed);
            self.consumed = 0;
        }
        self.values.extend_from_slice(&sequence.values);
        Ok(())
    }

    pub(super) fn take(&mut self, frames: usize) -> Result<Sequence> {
        if frames > self.frames() {
            return Err(VoiceError::new(
                "Composite queue does not have the requested rows",
            ));
        }
        let end = self.consumed + frames * self.channels;
        let values = if self.consumed == 0 && end == self.values.len() {
            self.consumed = 0;
            std::mem::take(&mut self.values)
        } else {
            let values = self.values[self.consumed..end].to_vec();
            self.consumed = end;
            if end == self.values.len() {
                self.values.clear();
                self.consumed = 0;
            }
            values
        };
        Sequence::new(frames, self.channels, values)
    }

    pub(super) fn push_owned(&mut self, sequence: Sequence) -> Result<()> {
        self.check_width(&sequence)?;
        if self.frames() == 0 {
            self.values = sequence.values;
            self.consumed = 0;
            Ok(())
        } else {
            self.append(&sequence)
        }
    }

    pub(super) fn ensure_empty(&self, name: &str) -> Result<()> {
        if self.frames() != 0 {
            return Err(VoiceError::new(format!(
                "Final {name} has {} unpaired rows",
                self.frames()
            )));
        }
        Ok(())
    }
}

#[derive(Clone, Default)]
pub(super) struct SumQueue {
    left: FrameQueue,
    right: FrameQueue,
}

impl SumQueue {
    pub(super) fn process(
        &mut self,
        left: Sequence,
        right: Sequence,
        flush: bool,
        name: &str,
    ) -> Result<Sequence> {
        if left.channels != right.channels {
            return Err(VoiceError::new(format!("{name} branch widths differ")));
        }
        self.left.push_owned(left)?;
        self.right.push_owned(right)?;
        let frames = self.left.frames().min(self.right.frames());
        let mut output = self.left.take(frames)?;
        let right = self.right.take(frames)?;
        for (target, value) in output.values.iter_mut().zip(right.values) {
            *target += value;
        }
        if flush {
            self.left.ensure_empty(name)?;
            self.right.ensure_empty(name)?;
        }
        Ok(output)
    }
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aligned_sum_transfers_storage_and_still_checks_width() {
        let mut queue = SumQueue::default();
        let left = Sequence::new(2, 2, vec![1., 2., 3., 4.]).unwrap();
        let allocation = left.values.as_ptr();
        let right = Sequence::new(2, 2, vec![4., 3., 2., 1.]).unwrap();
        let out = queue.process(left, right, true, "test").unwrap();
        assert_eq!(out.values, [5.; 4]);
        assert_eq!(out.values.as_ptr(), allocation);
        assert!(queue.process(Sequence::zeros(1, 3).unwrap(), Sequence::zeros(1, 3).unwrap(), true, "test").is_err());
    }

    #[test]
    fn staggered_sum_matches_aligned_sum_at_every_chunk_size() {
        for a in 1..10 {
            for b in 1..10 {
                let mut queue = SumQueue::default();
                let (mut i, mut j) = (0usize, 0usize);
                let mut result = Vec::new();
                while i < 37 || j < 37 {
                    let k = (i + a).min(37);
                    let l = (j + b).min(37);
                    let left = Sequence::new(k-i, 1, (i..k).map(|x| x as f32).collect()).unwrap();
                    let right = Sequence::new(l-j, 1, (j..l).map(|x| (x*x) as f32).collect()).unwrap();
                    result.extend(queue.process(left, right, k == 37 && l == 37, "test").unwrap().values);
                    (i, j) = (k, l);
                }
                assert_eq!(result, (0..37).map(|x| (x+x*x) as f32).collect::<Vec<_>>());
            }
        }
    }
}
