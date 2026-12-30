use std::{fmt, sync::Arc};

#[cfg(target_arch = "aarch64")]
use std::{arch::aarch64::*, cell::RefCell};

#[cfg(target_arch = "aarch64")]
thread_local! {
    static INTEGER_SUMS: RefCell<Vec<i16>> = const { RefCell::new(Vec::new()) };
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MatrixError {
    InvalidShape,
    InvalidLength {
        buffer: &'static str,
        expected: usize,
        actual: usize,
    },
    UnsupportedBits(u32),
    InvalidScale,
    Parallel(String),
    Cancelled,
}

impl fmt::Display for MatrixError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidShape => f.write_str("Dense matrix dimensions are empty or overflow"),
            Self::InvalidLength {
                buffer,
                expected,
                actual,
            } => write!(
                f,
                "Invalid {buffer} length: expected {expected}, got {actual}"
            ),
            Self::UnsupportedBits(bits) => {
                write!(f, "Unsupported integer matrix precision: {bits}")
            }
            Self::InvalidScale => {
                f.write_str("Integer matrix scale must be finite and nonnegative")
            }
            Self::Parallel(message) => f.write_str(message),
            Self::Cancelled => f.write_str("A newer edit superseded this synthesis task."),
        }
    }
}

impl std::error::Error for MatrixError {}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Quantization {
    pub bits: u32,

    pub input_exponent: i32,
}

#[derive(Clone)]
pub struct DenseMatrix {
    rows: usize,
    columns: usize,
    values: Arc<[f32]>,
    quantization: Option<Quantization>,
    integer: Option<IntegerMatrix>,
}

#[derive(Clone)]
struct IntegerMatrix {
    // Block-major: each 16-output block stores all inputs contiguously,
    // with outputs padded to `stride` by whole 16-lane blocks.
    weights: Arc<[i16]>,
    stride: usize,
    factors: Arc<[f32]>,
    input_scale: f32,
}

#[cfg(not(target_arch = "aarch64"))]
impl IntegerMatrix {
    fn frame(&self,input:&[f32],output:&mut[f32],accumulate:bool) {
        let mut sums=vec![0_i16;self.stride];
        for (&value,weights) in input.iter().zip(self.weights.chunks_exact(self.stride)) {
            let value=quantize_input(value,self.input_scale);
            for (sum,&weight) in sums.iter_mut().zip(weights) {
                *sum=sum.saturating_add(rounded_product(weight,value));
            }
        }
        self.scale(&sums,output,accumulate);
    }

    #[cfg(target_arch = "x86_64")]
    #[target_feature(enable = "avx2,fma")]
    unsafe fn frame_avx2(&self,input:&[f32],output:&mut[f32],accumulate:bool) {
        use std::arch::x86_64::*;
        let mut sums=vec![0_i16;self.stride];
        for (&value,weights) in input.iter().zip(self.weights.chunks_exact(self.stride)) {
            let value=_mm256_set1_epi16(quantize_input(value,self.input_scale));
            for (sum,weights) in sums.as_chunks_mut::<16>().0.iter_mut().zip(weights.as_chunks::<16>().0.iter()) {
                unsafe {
                    let product=_mm256_mulhrs_epi16(_mm256_loadu_si256(weights.as_ptr().cast()),value);
                    let total=_mm256_adds_epi16(_mm256_loadu_si256(sum.as_ptr().cast()),product);
                    _mm256_storeu_si256(sum.as_mut_ptr().cast(),total);
                }
            }
        }
        self.scale(&sums,output,accumulate);
    }

    #[inline(always)]
    fn scale(&self,sums:&[i16],output:&mut[f32],accumulate:bool) {
        for ((target,&sum),&factor) in output.iter_mut().zip(sums).zip(self.factors.iter()) {
            if accumulate {*target=(sum as f32).mul_add(factor,*target);}
            else {*target=(sum as f32)*factor;}
        }
    }
}

// PMULHRSW wraps its one overflowing product (MIN * MIN). SQrdmulh
// saturates that case, so narrow the widened rounded product without saturation.
#[cfg(target_arch = "aarch64")]
#[inline(always)]
unsafe fn rounded_product_neon(a: int16x8_t, b: int16x8_t) -> int16x8_t {
    unsafe {
        let low = vmull_s16(vget_low_s16(a), vget_low_s16(b));
        let high = vmull_high_s16(a, b);
        vcombine_s16(vrshrn_n_s32::<15>(low), vrshrn_n_s32::<15>(high))
    }
}

#[cfg(target_arch = "aarch64")]
impl IntegerMatrix {
    fn blocks(&self) -> usize {
        self.stride / 16
    }

    fn frame(&self, input: &[f32], output: &mut [f32], accumulate: bool) {
        self.frame_neon(input, output, accumulate);
    }

    #[cfg(target_arch = "aarch64")]
    fn frame_neon(&self, input: &[f32], output: &mut [f32], accumulate: bool) {
        let rows = self.factors.len();
        INTEGER_SUMS.with(|cell| {
            let columns = input.len();
            let mut quantized = cell.borrow_mut();
            if quantized.len() < columns {
                quantized.resize(columns, 0);
            }
            for (slot, &value) in quantized[..columns].iter_mut().zip(input) {
                *slot = quantize_input(value, self.input_scale);
            }
            let weights = self.weights.as_ptr();
            for block in 0..self.blocks() {
                let zero = unsafe { vdupq_n_s16(0) };
                let mut low = zero;
                let mut high = zero;
                let base = unsafe { weights.add(block * columns * 16) };
                for (input, &value) in quantized[..columns].iter().enumerate() {
                    unsafe {
                        let value = vdupq_n_s16(value);
                        let weight = base.add(input * 16);
                        low = vqaddq_s16(low, rounded_product_neon(vld1q_s16(weight), value));
                        high = vqaddq_s16(high, rounded_product_neon(vld1q_s16(weight.add(8)), value));
                    }
                }
                let mut sums = [0_i16; 16];
                unsafe {
                    vst1q_s16(sums.as_mut_ptr(), low);
                    vst1q_s16(sums.as_mut_ptr().add(8), high);
                }
                let count = (rows - block * 16).min(16);
                for lane in 0..count {
                    let output_index = block * 16 + lane;
                    let factor = self.factors[output_index];
                    let sum = sums[lane] as f32;
                    if accumulate {
                        output[output_index] = sum.mul_add(factor, output[output_index]);
                    } else {
                        output[output_index] = sum * factor;
                    }
                }
            }
        });
    }

    #[cfg(target_arch = "aarch64")]
    fn store_four_block(
        &self,
        block: usize,
        sums: &[[i16; 16]; 4],
        targets: &mut [&mut [f32]; 4],
        accumulate: bool,
    ) {
        let rows = self.factors.len();
        let count = (rows - block * 16).min(16);
        for lane in 0..count {
            let output_index = block * 16 + lane;
            let factor = self.factors[output_index];
            for frame in 0..4 {
                let sum = sums[frame][lane] as f32;
                let target = &mut *targets[frame];
                if accumulate {
                    target[output_index] = sum.mul_add(factor, target[output_index]);
                } else {
                    target[output_index] = sum * factor;
                }
            }
        }
    }

    #[cfg(target_arch = "aarch64")]
    fn accumulate_four_neon(
        &self, sources: [&[f32]; 4], targets: [&mut [f32]; 4], accumulate: bool,
    ) {
        let columns = self.weights.len() / self.stride;
        INTEGER_SUMS.with(|cell| {
            let mut quantized = cell.borrow_mut();
            let needed = columns * 4;
            if quantized.len() < needed {
                quantized.resize(needed, 0);
            }
            for (frame, source) in sources.iter().enumerate() {
                for (input, slot) in source
                    .iter()
                    .zip(quantized[frame * columns..(frame + 1) * columns].iter_mut())
                {
                    *slot = quantize_input(*input, self.input_scale);
                }
            }
            let weights = self.weights.as_ptr();
            let inputs = quantized.as_ptr();
            let mut targets = targets;
            let blocks = self.blocks();
            let mut block = 0;
            while block < blocks {
                if block + 1 < blocks {
                    let base0 = unsafe { weights.add(block * columns * 16) };
                    let base1 = unsafe { base0.add(columns * 16) };
                    let zero = unsafe { vdupq_n_s16(0) };
                    let mut a0l = zero;
                    let mut a0h = zero;
                    let mut a1l = zero;
                    let mut a1h = zero;
                    let mut a2l = zero;
                    let mut a2h = zero;
                    let mut a3l = zero;
                    let mut a3h = zero;
                    let mut b0l = zero;
                    let mut b0h = zero;
                    let mut b1l = zero;
                    let mut b1h = zero;
                    let mut b2l = zero;
                    let mut b2h = zero;
                    let mut b3l = zero;
                    let mut b3h = zero;
                    for input in 0..columns {
                        unsafe {
                            let wa0 = vld1q_s16(base0.add(input * 16));
                            let wa1 = vld1q_s16(base0.add(input * 16 + 8));
                            let wb0 = vld1q_s16(base1.add(input * 16));
                            let wb1 = vld1q_s16(base1.add(input * 16 + 8));
                            let v0 = vdupq_n_s16(*inputs.add(input));
                            a0l = vqaddq_s16(a0l, rounded_product_neon(wa0, v0));
                            a0h = vqaddq_s16(a0h, rounded_product_neon(wa1, v0));
                            b0l = vqaddq_s16(b0l, rounded_product_neon(wb0, v0));
                            b0h = vqaddq_s16(b0h, rounded_product_neon(wb1, v0));
                            let v1 = vdupq_n_s16(*inputs.add(columns + input));
                            a1l = vqaddq_s16(a1l, rounded_product_neon(wa0, v1));
                            a1h = vqaddq_s16(a1h, rounded_product_neon(wa1, v1));
                            b1l = vqaddq_s16(b1l, rounded_product_neon(wb0, v1));
                            b1h = vqaddq_s16(b1h, rounded_product_neon(wb1, v1));
                            let v2 = vdupq_n_s16(*inputs.add(2 * columns + input));
                            a2l = vqaddq_s16(a2l, rounded_product_neon(wa0, v2));
                            a2h = vqaddq_s16(a2h, rounded_product_neon(wa1, v2));
                            b2l = vqaddq_s16(b2l, rounded_product_neon(wb0, v2));
                            b2h = vqaddq_s16(b2h, rounded_product_neon(wb1, v2));
                            let v3 = vdupq_n_s16(*inputs.add(3 * columns + input));
                            a3l = vqaddq_s16(a3l, rounded_product_neon(wa0, v3));
                            a3h = vqaddq_s16(a3h, rounded_product_neon(wa1, v3));
                            b3l = vqaddq_s16(b3l, rounded_product_neon(wb0, v3));
                            b3h = vqaddq_s16(b3h, rounded_product_neon(wb1, v3));
                        }
                    }
                    let mut sums0 = [[0_i16; 16]; 4];
                    let mut sums1 = [[0_i16; 16]; 4];
                    unsafe {
                        vst1q_s16(sums0[0].as_mut_ptr(), a0l);
                        vst1q_s16(sums0[0].as_mut_ptr().add(8), a0h);
                        vst1q_s16(sums0[1].as_mut_ptr(), a1l);
                        vst1q_s16(sums0[1].as_mut_ptr().add(8), a1h);
                        vst1q_s16(sums0[2].as_mut_ptr(), a2l);
                        vst1q_s16(sums0[2].as_mut_ptr().add(8), a2h);
                        vst1q_s16(sums0[3].as_mut_ptr(), a3l);
                        vst1q_s16(sums0[3].as_mut_ptr().add(8), a3h);
                        vst1q_s16(sums1[0].as_mut_ptr(), b0l);
                        vst1q_s16(sums1[0].as_mut_ptr().add(8), b0h);
                        vst1q_s16(sums1[1].as_mut_ptr(), b1l);
                        vst1q_s16(sums1[1].as_mut_ptr().add(8), b1h);
                        vst1q_s16(sums1[2].as_mut_ptr(), b2l);
                        vst1q_s16(sums1[2].as_mut_ptr().add(8), b2h);
                        vst1q_s16(sums1[3].as_mut_ptr(), b3l);
                        vst1q_s16(sums1[3].as_mut_ptr().add(8), b3h);
                    }
                    self.store_four_block(block, &sums0, &mut targets, accumulate);
                    self.store_four_block(block + 1, &sums1, &mut targets, accumulate);
                    block += 2;
                    continue;
                }
                let zero = unsafe { vdupq_n_s16(0) };
                let mut low = [zero; 4];
                let mut high = [zero; 4];
                let base = unsafe { weights.add(block * columns * 16) };
                for input in 0..columns {
                    unsafe {
                        let weight = base.add(input * 16);
                        let w0 = vld1q_s16(weight);
                        let w1 = vld1q_s16(weight.add(8));
                        for frame in 0..4 {
                            let value = vdupq_n_s16(*inputs.add(frame * columns + input));
                            low[frame] = vqaddq_s16(low[frame], rounded_product_neon(w0, value));
                            high[frame] = vqaddq_s16(high[frame], rounded_product_neon(w1, value));
                        }
                    }
                }
                let mut sums = [[0_i16; 16]; 4];
                for frame in 0..4 {
                    unsafe {
                        vst1q_s16(sums[frame].as_mut_ptr(), low[frame]);
                        vst1q_s16(sums[frame].as_mut_ptr().add(8), high[frame]);
                    }
                }
                self.store_four_block(block, &sums, &mut targets, accumulate);
                block += 1;
            }
        });
    }

}

impl DenseMatrix {

    pub fn from_float(
        rows: usize,
        columns: usize,
        values: Arc<[f32]>,
    ) -> Result<Self, MatrixError> {
        check_length("float weights", elements(rows, columns)?, values.len())?;
        Ok(Self {
            rows,
            columns,
            values,
            quantization: None,
            integer: None,
        })
    }

    pub fn from_quantized(
        rows: usize,
        columns: usize,
        bits: u32,
        input_exponent: i32,
        scales: &[f32],
        values: &[u8],
    ) -> Result<Self, MatrixError> {
        Self::from_quantized_execution(rows,columns,bits,input_exponent,scales,values,false)
    }

    pub fn from_quantized_execution(
        rows:usize, columns:usize, bits:u32, input_exponent:i32,
        scales:&[f32], values:&[u8], integer_execution:bool,
    )->Result<Self,MatrixError> {
        let count = elements(rows, columns)?;
        let (bytes, divisor) = match bits {
            8 => (1, 1.0 / 128.0),
            16 => (2, 1.0 / 32768.0),
            _ => return Err(MatrixError::UnsupportedBits(bits)),
        };
        let expected = count.checked_mul(bytes).ok_or(MatrixError::InvalidShape)?;
        check_length("integer weights", expected, values.len())?;
        check_length("row scales", rows, scales.len())?;
        if scales
            .iter()
            .any(|scale| !scale.is_finite() || *scale < 0.0)
        {
            return Err(MatrixError::InvalidScale);
        }
        let mut decoded = vec![0.0; count];
        for (output, &scale) in scales.iter().enumerate() {
            let factor = scale * divisor;
            for input in 0..columns {
                let index = (input * rows + output) * bytes;
                let signed = if bits == 8 {
                    values[index] as i8 as f32
                } else {
                    i16::from_le_bytes([values[index], values[index + 1]]) as f32
                };
                decoded[output * columns + input] = signed * factor;
            }
        }

        let integer=if integer_execution && bits==16 {
            if !(-30..=30).contains(&input_exponent) {return Err(MatrixError::InvalidScale);}
            let input_scale=2.0_f32.powi(input_exponent);
            let stride=rows.next_multiple_of(16);
            let mut weights=vec![0_i16;columns.checked_mul(stride).ok_or(MatrixError::InvalidShape)?];
            for output in 0..rows {
                for input in 0..columns {
                    let index=(input*rows+output)*bytes;
                    #[cfg(target_arch = "aarch64")]
                    let packed = (output / 16 * columns + input) * 16 + output % 16;
                    #[cfg(not(target_arch = "aarch64"))]
                    let packed = input * stride + output;
                    weights[packed]=i16::from_le_bytes([values[index],values[index+1]]);
                }
            }
            Some(IntegerMatrix {weights:weights.into(),stride,input_scale,
                factors:scales.iter().map(|scale| scale/input_scale).collect()})
        } else {None};
        Ok(Self {
            rows,
            columns,
            values: decoded.into(),
            quantization: Some(Quantization {
                bits,
                input_exponent,
            }),
            integer,
        })
    }

    pub fn rows(&self) -> usize {
        self.rows
    }

    pub fn columns(&self) -> usize {
        self.columns
    }

    pub fn quantization(&self) -> Option<Quantization> {
        self.quantization
    }

    pub(super) fn has_integer_execution(&self)->bool {self.integer.is_some()}

    pub(super) fn integer_frame(&self,input:&[f32],output:&mut[f32],accumulate:bool)->bool {
        let Some(integer)=&self.integer else{return false};
        #[cfg(target_arch = "x86_64")]
        if std::is_x86_feature_detected!("avx2") && std::is_x86_feature_detected!("fma") {
            unsafe {integer.frame_avx2(input,output,accumulate);}
            return true;
        }
        integer.frame(input,output,accumulate);
        true
    }

    pub(super) fn integer_accumulate_four(
        &self, sources: [&[f32]; 4], targets: [&mut [f32]; 4], accumulate: bool,
    ) -> bool {
        #[cfg(target_arch = "aarch64")]
        {
            let Some(integer) = &self.integer else { return false };
            integer.accumulate_four_neon(sources, targets, accumulate);
            true
        }
        #[cfg(not(target_arch = "aarch64"))]
        {
            let [s0, s1, s2, s3] = sources;
            let [t0, t1, t2, t3] = targets;
            for (source, target) in [(s0, t0), (s1, t1), (s2, t2), (s3, t3)] {
                if !self.integer_frame(source, target, accumulate) { return false; }
            }
            true
        }
    }

    pub(super) fn row(&self, output: usize) -> &[f32] {
        &self.values[output * self.columns..(output + 1) * self.columns]
    }
}

#[inline(always)]
fn quantize_input(value:f32,scale:f32)->i16 {
    (value*scale).round_ties_even().clamp(-32768.0,32767.0) as i16
}

#[cfg(not(target_arch = "aarch64"))]
#[inline(always)]
fn rounded_product(a:i16,b:i16)->i16 {
    ((i32::from(a)*i32::from(b)+0x4000)>>15) as i16
}

pub(super) fn check_length(
    buffer: &'static str,
    expected: usize,
    actual: usize,
) -> Result<(), MatrixError> {
    if actual != expected {
        return Err(MatrixError::InvalidLength {
            buffer,
            expected,
            actual,
        });
    }
    Ok(())
}

fn elements(rows: usize, columns: usize) -> Result<usize, MatrixError> {
    if rows == 0 || columns == 0 {
        return Err(MatrixError::InvalidShape);
    }
    rows.checked_mul(columns).ok_or(MatrixError::InvalidShape)
}


#[cfg(test)]
mod integer_parity_tests {
    use super::*;

    #[test]
    fn packed_frames_match_reference_for_extremes_and_partial_blocks() {
        for rows in [1, 15, 16, 17, 32, 37] {
            let columns = 7;
            let samples = [-32768., -32767., 0.5, 2.5, 32767., 65536., -3.5];
            let table = [-32768_i16, 32767, -1, 0, 1, -16384, 16384, 30000];
            let weights: Vec<i16> = (0..rows*columns).map(|i| table[(i+i/9)%table.len()]).collect();
            let bytes = weights.iter().flat_map(|q| q.to_le_bytes()).collect::<Vec<_>>();
            let scales = vec![0.25; rows];
            let matrix = DenseMatrix::from_quantized_execution(rows, columns, 16, 0, &scales, &bytes, true).unwrap();
            for accumulate in [false, true] {
                let mut actual = vec![1.375; rows];
                assert!(matrix.integer_frame(&samples, &mut actual, accumulate));
                for r in 0..rows {
                    let mut sum = 0i16;
                    for (i, &sample) in samples.iter().enumerate() {
                        let q = sample.round_ties_even().clamp(-32768., 32767.) as i32;
                        let product = ((i32::from(weights[i*rows+r]) * q + 16384) >> 15) as i16;
                        sum = sum.saturating_add(product);
                    }
                    let expected = (sum as f32)*0.25 + if accumulate {1.375} else {0.0};
                    assert_eq!(actual[r].to_bits(), expected.to_bits());
                }
                let mut four = [(); 4].map(|_| vec![1.375; rows]);
                let targets = four.each_mut().map(Vec::as_mut_slice);
                assert!(matrix.integer_accumulate_four([&samples; 4], targets, accumulate));
                assert!(four.iter().all(|row| row == &actual));
            }
        }
    }
}
