mod batch;

use std::sync::Arc;

use super::matrix::{DenseMatrix, MatrixError, check_length};

pub const AFFINE_TYPE_ID: [u8; 16] = [
    0xff, 0xe7, 0x93, 0xdc, 0x27, 0x62, 0x4c, 0x3d, 0x31, 0xda, 0xe4, 0x51, 0x2f, 0x20, 0xf1, 0xc1,
];

#[derive(Clone)]
pub struct Affine {
    matrix: DenseMatrix,
    bias: Option<Arc<[f32]>>,
}

impl Affine {
    pub fn new(matrix: DenseMatrix, bias: Option<Arc<[f32]>>) -> Result<Self, MatrixError> {
        if let Some(bias) = &bias {
            check_length("affine bias", matrix.rows(), bias.len())?;
        }
        Ok(Self { matrix, bias })
    }

    pub fn input_channels(&self) -> usize {
        self.matrix.columns()
    }

    pub fn output_channels(&self) -> usize {
        self.matrix.rows()
    }

    pub fn matrix(&self) -> &DenseMatrix {
        &self.matrix
    }

    pub fn bias(&self) -> Option<&[f32]> {
        self.bias.as_deref()
    }

    pub fn execute_accumulate(&self, input: &[f32], output: &mut [f32]) -> Result<(), MatrixError> {
        check_length("affine input", self.input_channels(), input.len())?;
        check_length("affine output", self.output_channels(), output.len())?;
        if self.matrix.integer_frame(input,output,true) {
            if let Some(bias)=&self.bias {for (value,bias) in output.iter_mut().zip(bias.iter()) {*value+=bias;}}
            return Ok(());
        }
        #[cfg(target_arch = "aarch64")]
        if self.input_channels() >= 4 && self.output_channels() >= 4 {
            self.execute_accumulate_neon(input, output);
            return Ok(());
        }
        for (channel, target) in output.iter_mut().enumerate() {
            let mut value = baseline_dot_from(self.matrix.row(channel), input, *target);
            if let Some(bias) = &self.bias {
                value += bias[channel];
            }
            *target = value;
        }
        Ok(())
    }

    #[cfg(target_arch = "aarch64")]
    fn execute_accumulate_neon(&self, input: &[f32], output: &mut [f32]) {
        use std::arch::aarch64::{
            vaddq_f32, vdupq_n_f32, vld1q_f32, vmulq_f32,
            vreinterpretq_f32_f64, vreinterpretq_f64_f32, vst1q_f32, vtrn1q_f32,
            vtrn1q_f64, vtrn2q_f32, vtrn2q_f64,
        };
        let inputs = self.input_channels();
        let outputs = self.output_channels();
        let bias = self.bias.as_deref();
        let mut channel = 0;
        unsafe {
            while channel + 4 <= outputs {
                let rows = [
                    self.matrix.row(channel),
                    self.matrix.row(channel + 1),
                    self.matrix.row(channel + 2),
                    self.matrix.row(channel + 3),
                ];
                let mut sum = vld1q_f32(output.as_ptr().add(channel));
                let mut k = 0;
                while k + 4 <= inputs {
                    let r0 = vld1q_f32(rows[0].as_ptr().add(k));
                    let r1 = vld1q_f32(rows[1].as_ptr().add(k));
                    let r2 = vld1q_f32(rows[2].as_ptr().add(k));
                    let r3 = vld1q_f32(rows[3].as_ptr().add(k));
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
                    let p0 = vmulq_f32(c0, vdupq_n_f32(*input.get_unchecked(k)));
                    let p1 = vmulq_f32(c1, vdupq_n_f32(*input.get_unchecked(k + 1)));
                    let p2 = vmulq_f32(c2, vdupq_n_f32(*input.get_unchecked(k + 2)));
                    let p3 = vmulq_f32(c3, vdupq_n_f32(*input.get_unchecked(k + 3)));
                    let inner = vaddq_f32(vaddq_f32(p2, p1), vaddq_f32(p0, sum));
                    sum = vaddq_f32(p3, inner);
                    k += 4;
                }
                while k < inputs {
                    let weights = [
                        *rows[0].get_unchecked(k),
                        *rows[1].get_unchecked(k),
                        *rows[2].get_unchecked(k),
                        *rows[3].get_unchecked(k),
                    ];
                    let product = vmulq_f32(
                        vld1q_f32(weights.as_ptr()),
                        vdupq_n_f32(*input.get_unchecked(k)),
                    );
                    sum = vaddq_f32(sum, product);
                    k += 1;
                }
                if let Some(bias) = bias {
                    sum = vaddq_f32(sum, vld1q_f32(bias.as_ptr().add(channel)));
                }
                vst1q_f32(output.as_mut_ptr().add(channel), sum);
                channel += 4;
            }
        }
        for (offset, target) in output[channel..].iter_mut().enumerate() {
            let index = channel + offset;
            let mut value = baseline_dot_from(self.matrix.row(index), input, *target);
            if let Some(bias) = self.bias.as_deref() {
                value += bias[index];
            }
            *target = value;
        }
    }

    pub fn execute(&self, input: &[f32], output: &mut [f32]) -> Result<(), MatrixError> {
        self.execute_batch(input, output, 1)
    }

    pub fn execute_batch(
        &self,
        input: &[f32],
        output: &mut [f32],
        frames: usize,
    ) -> Result<(), MatrixError> {

        #[cfg(feature = "synth-profile")]
        let _profile = (frames > 1).then(|| crate::synthesis::profiling::span("op.affine.batch"));
        let inputs = frames
            .checked_mul(self.input_channels())
            .ok_or(MatrixError::InvalidShape)?;
        let outputs = frames
            .checked_mul(self.output_channels())
            .ok_or(MatrixError::InvalidShape)?;
        check_length("affine input", inputs, input.len())?;
        check_length("affine output", outputs, output.len())?;
        self.execute_frames(input, output, frames)
    }
}

fn baseline_dot(weights: &[f32], input: &[f32]) -> f32 {
    baseline_dot_from(weights, input, 0.0)
}

fn baseline_dot_from(weights: &[f32], input: &[f32], mut sum: f32) -> f32 {
    let mut chunks = weights
        .as_chunks::<4>()
        .0
        .iter()
        .zip(input.as_chunks::<4>().0.iter());
    for (weights, input) in &mut chunks {
        let p0 = weights[0] * input[0];
        let p1 = weights[1] * input[1];
        let p2 = weights[2] * input[2];
        let p3 = weights[3] * input[3];

        sum = p3 + ((p2 + p1) + (p0 + sum));
    }
    let tail = weights.len() / 4 * 4;
    for (&weight, &value) in weights[tail..].iter().zip(&input[tail..]) {
        sum += weight * value;
    }
    sum
}
