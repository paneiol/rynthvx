#[cfg(target_arch = "x86_64")]
mod avx2;
mod parallel;
#[cfg(target_arch = "x86_64")]
mod sse2;

#[cfg(target_arch = "x86_64")]
fn avx2_available() -> bool {
    #[cfg(feature = "acoustic-diagnostic")]
    {
        static DISABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        if *DISABLED
            .get_or_init(|| std::env::var_os("RYNTHV_DIAGNOSTIC_SSE2").is_some_and(|s| s == "1"))
        {
            return false;
        }
    }
    std::is_x86_feature_detected!("avx2")
}

#[cfg(not(target_arch = "x86_64"))]
#[path = "kernel/portable.rs"]
mod sse2;

use super::{
    ConvolutionConfig, ConvolutionError,
    packing::{OUTPUT_BLOCK, PackedWeights},
};
use crate::synthesis::execution::{self, Cancellation};
use sse2::{Output, accumulate_four, accumulate_four_pair, accumulate_one, accumulate_one_pair};

impl PackedWeights {
    pub(super) fn execute_pending(
        &self,
        config: ConvolutionConfig,
        pending: &[f32],
        output: &mut [f32],
        bias: Option<&[f32]>,
    ) -> Result<(), ConvolutionError> {
        let cancellation = execution::current();
        let macs_per_frame = self
            .input_channels()
            .saturating_mul(self.output_channels())
            .saturating_mul(config.kernel);
        parallel::for_frames(
            output,
            self.output_channels(),
            macs_per_frame,
            |first, target| {
                self.execute_frames(config, pending, first, target, bias, cancellation.as_ref())
            },
        )
    }

    fn execute_frames(
        &self,
        config: ConvolutionConfig,
        pending: &[f32],
        first_frame: usize,
        output: &mut [f32],
        bias_of: Option<&[f32]>,
        cancellation: Option<&Cancellation>,
    ) -> Result<(), ConvolutionError> {
        let bias = bias_of;
        let inputs = self.input_channels();
        let outputs = self.output_channels();
        let frames = output.len() / outputs;
        if let Some(taps) = &self.integer_taps {
            let mut frame = 0;
            while frames - frame >= 4 {
                check_cancelled(cancellation)?;
                let start = frame * outputs;
                let block = &mut output[start..start + 4 * outputs];
                let (t0, rest) = block.split_at_mut(outputs);
                let (t1, rest) = rest.split_at_mut(outputs);
                let (t2, t3) = rest.split_at_mut(outputs);
                t0.fill(0.0);
                t1.fill(0.0);
                t2.fill(0.0);
                t3.fill(0.0);
                for (tap, matrix) in taps.iter().enumerate() {
                    let rows = [
                        source_row(pending, first_frame + frame, tap, inputs, config),
                        source_row(pending, first_frame + frame + 1, tap, inputs, config),
                        source_row(pending, first_frame + frame + 2, tap, inputs, config),
                        source_row(pending, first_frame + frame + 3, tap, inputs, config),
                    ];
                    if let [Some(a), Some(b), Some(c), Some(d)] = rows {
                        if !matrix.integer_accumulate_four([a, b, c, d], [&mut *t0, &mut *t1, &mut *t2, &mut *t3], true) {
                            for (source, target) in [(a, &mut *t0), (b, &mut *t1), (c, &mut *t2), (d, &mut *t3)] {
                                for (channel, value) in target.iter_mut().enumerate() {
                                    for (&weight, &input) in matrix.row(channel).iter().zip(source) {
                                        *value += weight * input;
                                    }
                                }
                            }
                        }
                    } else {
                        for (offset, source) in rows.into_iter().enumerate() {
                            let Some(source) = source else { continue };
                            let target = match offset {
                                0 => &mut *t0,
                                1 => &mut *t1,
                                2 => &mut *t2,
                                _ => &mut *t3,
                            };
                            if !matrix.integer_frame(source, target, true) {
                                for (channel, value) in target.iter_mut().enumerate() {
                                    for (&weight, &input) in matrix.row(channel).iter().zip(source) {
                                        *value += weight * input;
                                    }
                                }
                            }
                        }
                    }
                }
                if let Some(bias) = bias {
                    for target in [&mut *t0, &mut *t1, &mut *t2, &mut *t3] {
                        for (value, bias) in target.iter_mut().zip(bias) {
                            *value += bias;
                        }
                    }
                }
                frame += 4;
            }
            for (offset, target) in output[frame * outputs..].chunks_exact_mut(outputs).enumerate() {
                check_cancelled(cancellation)?;
                target.fill(0.0);
                let frame = frame + offset;
                for (tap, matrix) in taps.iter().enumerate() {
                    if let Some(source) =
                        source_row(pending, first_frame + frame, tap, inputs, config)
                        && !matrix.integer_frame(source, target, true) {
                            for (channel, value) in target.iter_mut().enumerate() {
                                for (&weight, &input) in matrix.row(channel).iter().zip(source) {
                                    *value += weight * input;
                                }
                            }
                        }
                }
                if let Some(bias) = bias {
                    for (value, bias) in target.iter_mut().zip(bias) {
                        *value += bias;
                    }
                }
            }
            return Ok(());
        }
        #[cfg(target_arch = "x86_64")]
        if avx2_available() {
            // Keep integer execution separate from the floating-point backend.
            return unsafe {
                avx2::execute_frames(
                    self,
                    config,
                    pending,
                    first_frame,
                    output,
                    bias,
                    cancellation,
                )
            };
        }
        let block_count = self.block_count();
        let mut block = 0;
        while block < block_count {
            check_cancelled(cancellation)?;
            let channel = block * OUTPUT_BLOCK;
            let width = (outputs - channel).min(OUTPUT_BLOCK);
            let bias0 = bias_of.map(|values| Output::load(&values[channel..channel + width]));
            if block + 1 < block_count {
                let channel1 = (block + 1) * OUTPUT_BLOCK;
                let width1 = (outputs - channel1).min(OUTPUT_BLOCK);
                let weights0 = self.block(block);
                let weights1 = self.block(block + 1);
                let bias1 = bias.map(|values| Output::load(&values[channel1..channel1 + width1]));
                let mut frame = 0;
                while frames - frame >= 4 {
                    if frame.is_multiple_of(32) {
                        check_cancelled(cancellation)?;
                    }
                    let mut sums0 = [Output::zero(); 4];
                    let mut sums1 = [Output::zero(); 4];
                    for tap in 0..weights0.len() / (inputs * OUTPUT_BLOCK) {
                        let offset = tap * inputs * OUTPUT_BLOCK;
                        let w0 = &weights0[offset..offset + inputs * OUTPUT_BLOCK];
                        let w1 = &weights1[offset..offset + inputs * OUTPUT_BLOCK];
                        let rows: [_; 4] = std::array::from_fn(|row| {
                            source_row(pending, first_frame + frame + row, tap, inputs, config)
                        });
                        if let [Some(a), Some(b), Some(c), Some(d)] = rows {
                            accumulate_four_pair(w0, w1, [a, b, c, d], &mut sums0, &mut sums1);
                        } else {
                            for (index, row) in rows.into_iter().enumerate() {
                                if let Some(row) = row {
                                    accumulate_one(w0, row, &mut sums0[index]);
                                    accumulate_one(w1, row, &mut sums1[index]);
                                }
                            }
                        }
                    }
                    for (row, sum) in sums0.into_iter().enumerate() {
                        let mut sum = sum;
                        if let Some(bias) = bias0 {
                            sum.add(bias);
                        }
                        let start = (frame + row) * outputs + channel;
                        sum.store(&mut output[start..start + width]);
                    }
                    for (row, sum) in sums1.into_iter().enumerate() {
                        let mut sum = sum;
                        if let Some(bias) = bias1 {
                            sum.add(bias);
                        }
                        let start = (frame + row) * outputs + channel1;
                        sum.store(&mut output[start..start + width1]);
                    }
                    frame += 4;
                }
                for frame in frame..frames {
                    let mut sum0 = Output::zero();
                    let mut sum1 = Output::zero();
                    for tap in 0..weights0.len() / (inputs * OUTPUT_BLOCK) {
                        let offset = tap * inputs * OUTPUT_BLOCK;
                        let w0 = &weights0[offset..offset + inputs * OUTPUT_BLOCK];
                        let w1 = &weights1[offset..offset + inputs * OUTPUT_BLOCK];
                        if let Some(row) =
                            source_row(pending, first_frame + frame, tap, inputs, config)
                        {
                            accumulate_one(w0, row, &mut sum0);
                            accumulate_one(w1, row, &mut sum1);
                        }
                    }
                    if let Some(bias) = bias0 {
                        sum0.add(bias);
                    }
                    if let Some(bias) = bias1 {
                        sum1.add(bias);
                    }
                    let start = frame * outputs + channel;
                    sum0.store(&mut output[start..start + width]);
                    let start = frame * outputs + channel1;
                    sum1.store(&mut output[start..start + width1]);
                }
                block += 2;
                continue;
            }
            let weights = self.block(block);
            let mut frame = 0;
            while frames - frame >= 4 {
                if frame.is_multiple_of(32) {
                    check_cancelled(cancellation)?;
                }
                let mut sums = [Output::zero(); 4];
                for (tap, weights) in weights.chunks_exact(inputs * OUTPUT_BLOCK).enumerate() {
                    let rows: [_; 4] = std::array::from_fn(|row| {
                        source_row(pending, first_frame + frame + row, tap, inputs, config)
                    });
                    if let [Some(a), Some(b), Some(c), Some(d)] = rows {
                        accumulate_four(weights, [a, b, c, d], &mut sums);
                    } else {
                        for (sum, row) in sums.iter_mut().zip(rows) {
                            if let Some(row) = row {
                                accumulate_one(weights, row, sum);
                            }
                        }
                    }
                }
                for (row, mut sum) in sums.into_iter().enumerate() {
                    if let Some(bias) = bias0 {
                        sum.add(bias);
                    }
                    let start = (frame + row) * outputs + channel;
                    sum.store(&mut output[start..start + width]);
                }
                frame += 4;
            }
            for frame in frame..frames {
                let mut sum = Output::zero();
                for (tap, weights) in weights.chunks_exact(inputs * OUTPUT_BLOCK).enumerate() {
                    if let Some(row) = source_row(pending, first_frame + frame, tap, inputs, config)
                    {
                        accumulate_one(weights, row, &mut sum);
                    }
                }
                if let Some(bias) = bias0 {
                    sum.add(bias);
                }
                let start = frame * outputs + channel;
                sum.store(&mut output[start..start + width]);
            }
            block += 1;
        }
        check_cancelled(cancellation)
    }

    pub(super) fn accumulate(&self, tap: usize, source: &[f32], target: &mut [f32]) {
        if let Some(taps) = &self.integer_taps {
            let matrix = &taps[tap];
            if matrix.integer_frame(source, target, true) {
                return;
            }
            for (channel, value) in target.iter_mut().enumerate() {
                for (&weight, &input) in matrix.row(channel).iter().zip(source) {
                    *value += weight * input;
                }
            }
            return;
        }
        #[cfg(target_arch = "x86_64")]
        if avx2_available() {
            unsafe { avx2::accumulate(self, tap, source, target) };
            return;
        }
        let tap_start = tap * self.input_channels() * OUTPUT_BLOCK;
        let tap_end = tap_start + self.input_channels() * OUTPUT_BLOCK;
        let mut blocks = self.blocks();
        let mut targets = target.chunks_mut(OUTPUT_BLOCK);
        while let Some(target0) = targets.next() {
            let weights0 = blocks.next().expect("packed block count matches output width");
            if let Some(target1) = targets.next() {
                let weights1 = blocks.next().expect("packed block count matches output width");
                let mut sum0 = Output::load(target0);
                let mut sum1 = Output::load(target1);
                accumulate_one_pair(
                    &weights0[tap_start..tap_end],
                    &weights1[tap_start..tap_end],
                    source,
                    &mut sum0,
                    &mut sum1,
                );
                sum0.store(target0);
                sum1.store(target1);
            } else {
                let mut sum = Output::load(target0);
                accumulate_one(&weights0[tap_start..tap_end], source, &mut sum);
                sum.store(target0);
            }
        }
    }
}

#[inline]
fn check_cancelled(cancellation: Option<&Cancellation>) -> Result<(), ConvolutionError> {
    if cancellation.is_some_and(Cancellation::is_cancelled) {
        Err(ConvolutionError::Cancelled)
    } else {
        Ok(())
    }
}

#[inline]
fn source_row(
    pending: &[f32],
    frame: usize,
    tap: usize,
    inputs: usize,
    config: ConvolutionConfig,
) -> Option<&[f32]> {
    let start = (frame * config.stride + tap * config.dilation) * inputs;
    pending.get(start..start + inputs)
}
