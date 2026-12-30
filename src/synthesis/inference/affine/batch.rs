use super::{Affine, MatrixError, baseline_dot};
use crate::synthesis::{
    execution::{self, Cancellation},
    inference::parallel,
};
use rayon::prelude::*;

const MIN_PARALLEL_MACS: usize = 2 * 1024 * 1024;
const MIN_TASK_MACS: usize = 256 * 1024;

impl Affine {
    pub(super) fn execute_frames(
        &self,
        input: &[f32],
        output: &mut [f32],
        frames: usize,
    ) -> Result<(), MatrixError> {

        if frames < 8 {
            return self.execute_block(input, output, None);
        }
        let cancellation = execution::current();
        let macs = self.input_channels().saturating_mul(self.output_channels());
        if frames.saturating_mul(macs) < MIN_PARALLEL_MACS {
            return self.execute_block(input, output, cancellation.as_ref());
        }
        let pool = parallel::pool().map_err(MatrixError::Parallel)?;
        let grain = frames
            .div_ceil(pool.current_num_threads() * 2)
            .max(MIN_TASK_MACS.div_ceil(macs))
            .min(frames);
        if pool.current_num_threads() == 1 || grain == frames {
            return self.execute_block(input, output, cancellation.as_ref());
        }
        #[cfg(feature = "synth-profile")]
        let work = crate::synthesis::profiling::parallel_work("kernel.affine.blocks");
        pool.install(|| {
            output
                .par_chunks_mut(grain * self.output_channels())
                .enumerate()
                .try_for_each(|(index, target)| {
                    let first = index * grain * self.input_channels();
                    let count = target.len() / self.output_channels() * self.input_channels();
                    #[cfg(feature = "synth-profile")]
                    return work.measure(|| {
                        self.execute_block(
                            &input[first..first + count],
                            target,
                            cancellation.as_ref(),
                        )
                    });
                    #[cfg(not(feature = "synth-profile"))]
                    self.execute_block(&input[first..first + count], target, cancellation.as_ref())
                })
        })
    }

    fn execute_block(
        &self,
        input: &[f32],
        output: &mut [f32],
        cancellation: Option<&Cancellation>,
    ) -> Result<(), MatrixError> {
        #[cfg(target_arch = "aarch64")]
        {
            let frames = output.len() / self.output_channels();
            if frames >= 4 {
                if self.matrix.has_integer_execution() {
                    return self.execute_block_integer_neon(input, output, frames, cancellation);
                }
                return self.execute_block_neon(input, output, frames, cancellation);
            }
        }
        self.execute_block_scalar(input, output, cancellation)
    }

    #[cfg(target_arch = "aarch64")]
    fn execute_block_integer_neon(
        &self,
        input: &[f32],
        output: &mut [f32],
        frames: usize,
        cancellation: Option<&Cancellation>,
    ) -> Result<(), MatrixError> {
        let inputs = self.input_channels();
        let outputs = self.output_channels();
        let mut frame = 0;
        while frames - frame >= 4 {
            if cancellation.is_some_and(Cancellation::is_cancelled) {
                return Err(MatrixError::Cancelled);
            }
            let block = &mut output[frame * outputs..(frame + 4) * outputs];
            let (t0, rest) = block.split_at_mut(outputs);
            let (t1, rest) = rest.split_at_mut(outputs);
            let (t2, t3) = rest.split_at_mut(outputs);
            let s = &input[frame * inputs..(frame + 4) * inputs];
            let sources = [
                &s[..inputs],
                &s[inputs..2 * inputs],
                &s[2 * inputs..3 * inputs],
                &s[3 * inputs..],
            ];
            if self.matrix.integer_accumulate_four(sources, [t0, t1, t2, t3], false) {
                if let Some(bias) = &self.bias {
                    for row in 0..4 {
                        let target = &mut output[(frame + row) * outputs..(frame + row + 1) * outputs];
                        for (value, bias) in target.iter_mut().zip(bias.iter()) {
                            *value += bias;
                        }
                    }
                }
            } else {
                return self.execute_block_scalar(
                    &input[frame * inputs..],
                    &mut output[frame * outputs..],
                    cancellation,
                );
            }
            frame += 4;
        }
        if frame < frames {
            self.execute_block_scalar(
                &input[frame * inputs..frames * inputs],
                &mut output[frame * outputs..frames * outputs],
                cancellation,
            )?;
        }
        Ok(())
    }

    #[cfg(target_arch = "aarch64")]
    fn execute_block_neon(
        &self,
        input: &[f32],
        output: &mut [f32],
        frames: usize,
        cancellation: Option<&Cancellation>,
    ) -> Result<(), MatrixError> {
        use std::arch::aarch64::{
            float32x4_t, vaddq_f32, vdupq_n_f32, vld1q_f32, vmulq_f32, vreinterpretq_f32_f64,
            vreinterpretq_f64_f32, vst1q_f32, vtrn1q_f32, vtrn1q_f64, vtrn2q_f32, vtrn2q_f64,
        };

        let inputs = self.input_channels();
        let outputs = self.output_channels();
        let vector_frames = frames / 4 * 4;
        let groups = vector_frames / 4;
        if groups == 0 {
            return self.execute_block_scalar(input, output, cancellation);
        }
        // Transpose the input block to `[input_channel][frame]` so four frames
        // are contiguous for the vector dot products below.
        let mut transposed = vec![0.0_f32; inputs * vector_frames];
        unsafe {
            let source = input.as_ptr();
            let target = transposed.as_mut_ptr();
            for frame in (0..vector_frames).step_by(4) {
                for channel in (0..inputs).step_by(4) {
                    if channel + 4 <= inputs {
                        let r0 = vld1q_f32(source.add(frame * inputs + channel));
                        let r1 = vld1q_f32(source.add((frame + 1) * inputs + channel));
                        let r2 = vld1q_f32(source.add((frame + 2) * inputs + channel));
                        let r3 = vld1q_f32(source.add((frame + 3) * inputs + channel));
                        let t0 = vtrn1q_f32(r0, r1);
                        let t1 = vtrn2q_f32(r0, r1);
                        let t2 = vtrn1q_f32(r2, r3);
                        let t3 = vtrn2q_f32(r2, r3);
                        let c0 = vreinterpretq_f32_f64(vtrn1q_f64(
                            vreinterpretq_f64_f32(t0),
                            vreinterpretq_f64_f32(t2),
                        ));
                        let c2 = vreinterpretq_f32_f64(vtrn2q_f64(
                            vreinterpretq_f64_f32(t0),
                            vreinterpretq_f64_f32(t2),
                        ));
                        let c1 = vreinterpretq_f32_f64(vtrn1q_f64(
                            vreinterpretq_f64_f32(t1),
                            vreinterpretq_f64_f32(t3),
                        ));
                        let c3 = vreinterpretq_f32_f64(vtrn2q_f64(
                            vreinterpretq_f64_f32(t1),
                            vreinterpretq_f64_f32(t3),
                        ));
                        vst1q_f32(target.add(channel * vector_frames + frame), c0);
                        vst1q_f32(target.add((channel + 1) * vector_frames + frame), c1);
                        vst1q_f32(target.add((channel + 2) * vector_frames + frame), c2);
                        vst1q_f32(target.add((channel + 3) * vector_frames + frame), c3);
                    } else {
                        for offset in channel..inputs {
                            for row in 0..4 {
                                *target.add(offset * vector_frames + frame + row) =
                                    *source.add((frame + row) * inputs + offset);
                            }
                        }
                    }
                }
            }
        }
        let zero = unsafe { vdupq_n_f32(0.0) };
        let bias = self.bias.as_deref();
        unsafe {
            let mut sums: Vec<float32x4_t> = vec![zero; groups];
            let transposed_ptr = transposed.as_ptr();
            let output_ptr = output.as_mut_ptr();
            for channel in 0..outputs {
                if channel.is_multiple_of(32)
                    && cancellation.is_some_and(Cancellation::is_cancelled)
                {
                    return Err(MatrixError::Cancelled);
                }
                sums.fill(zero);
                let weights = self.matrix.row(channel);
                debug_assert_eq!(weights.len(), inputs);
                let mut k = 0;
                while k + 4 <= inputs {
                    let w0 = vdupq_n_f32(*weights.get_unchecked(k));
                    let w1 = vdupq_n_f32(*weights.get_unchecked(k + 1));
                    let w2 = vdupq_n_f32(*weights.get_unchecked(k + 2));
                    let w3 = vdupq_n_f32(*weights.get_unchecked(k + 3));
                    let base = transposed_ptr.add(k * vector_frames);
                    for group in 0..groups {
                        let offset = group * 4;
                        let p0 = vmulq_f32(vld1q_f32(base.add(offset)), w0);
                        let p1 = vmulq_f32(vld1q_f32(base.add(vector_frames + offset)), w1);
                        let p2 = vmulq_f32(vld1q_f32(base.add(2 * vector_frames + offset)), w2);
                        let p3 = vmulq_f32(vld1q_f32(base.add(3 * vector_frames + offset)), w3);
                        let sum = sums[group];
                        let inner = vaddq_f32(vaddq_f32(p2, p1), vaddq_f32(p0, sum));
                        sums[group] = vaddq_f32(p3, inner);
                    }
                    k += 4;
                }
                while k < inputs {
                    let weight = vdupq_n_f32(*weights.get_unchecked(k));
                    let base = transposed_ptr.add(k * vector_frames);
                    for group in 0..groups {
                        let offset = group * 4;
                        let product = vmulq_f32(vld1q_f32(base.add(offset)), weight);
                        sums[group] = vaddq_f32(sums[group], product);
                    }
                    k += 1;
                }
                let bias_value = bias.map(|values| vdupq_n_f32(*values.get_unchecked(channel)));
                let mut lanes = [0.0_f32; 4];
                for group in 0..groups {
                    let mut sum = sums[group];
                    if let Some(bias_value) = bias_value {
                        sum = vaddq_f32(sum, bias_value);
                    }
                    vst1q_f32(lanes.as_mut_ptr(), sum);
                    let row = group * 4;
                    output_ptr.add(row * outputs + channel).write(lanes[0]);
                    output_ptr.add((row + 1) * outputs + channel).write(lanes[1]);
                    output_ptr.add((row + 2) * outputs + channel).write(lanes[2]);
                    output_ptr.add((row + 3) * outputs + channel).write(lanes[3]);
                }
            }
        }
        // Remaining frames keep the scalar order and do not use vector lanes.
        if vector_frames < frames {
            let first = vector_frames * inputs;
            let last = frames * inputs;
            let out_first = vector_frames * outputs;
            self.execute_block_scalar(&input[first..last], &mut output[out_first..], cancellation)?;
        }
        Ok(())
    }

    fn execute_block_scalar(
        &self,
        input: &[f32],
        output: &mut [f32],
        cancellation: Option<&Cancellation>,
    ) -> Result<(), MatrixError> {
        for (input, output) in input
            .chunks_exact(self.input_channels())
            .zip(output.chunks_exact_mut(self.output_channels()))
        {
            if cancellation.is_some_and(Cancellation::is_cancelled) {
                return Err(MatrixError::Cancelled);
            }
            if self.matrix.integer_frame(input, output, false) {
                if let Some(bias) = &self.bias {
                    for (value, bias) in output.iter_mut().zip(bias.iter()) {
                        *value += bias;
                    }
                }
                continue;
            }
            for (channel, target) in output.iter_mut().enumerate() {
                let mut value = baseline_dot(self.matrix.row(channel), input);
                if let Some(bias) = &self.bias {
                    value += bias[channel];
                }
                *target = value;
            }
        }
        Ok(())
    }

}
