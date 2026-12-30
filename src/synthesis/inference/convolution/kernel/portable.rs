//! Portable packed convolution kernel for targets without SSE2 (e.g. aarch64).
//!
//! Lane arithmetic is independent and the reduction walks inputs in the same
//! order as the SSE2 backend: for each input channel, `sum += weight * sample`
//! with no reassociation or FMA contraction. Results are therefore bit-identical
//! to the x86-64 path, which keeps generated audio reproducible across hosts.

#[derive(Clone, Copy)]
pub(super) struct Output {
    lanes: [f32; 8],
}

impl Output {
    #[inline(always)]
    pub(super) fn zero() -> Self {
        Self { lanes: [0.0; 8] }
    }

    #[inline(always)]
    pub(super) fn load(values: &[f32]) -> Self {
        debug_assert!(values.len() <= 8);
        let mut lanes = [0.0; 8];
        if values.len() == 8 {
            lanes.copy_from_slice(values);
        } else {
            for (lane, &value) in lanes.iter_mut().zip(values) {
                *lane = value;
            }
        }
        Self { lanes }
    }

    #[inline(always)]
    pub(super) fn store(self, values: &mut [f32]) {
        debug_assert!(values.len() <= 8);
        // Partial output blocks only expose the real lanes; padding stays here.
        if values.len() == 8 {
            values.copy_from_slice(&self.lanes);
        } else {
            for (target, &lane) in values.iter_mut().zip(&self.lanes) {
                *target = lane;
            }
        }
    }

    #[inline(always)]
    pub(super) fn add(&mut self, value: Self) {
        for (lane, addend) in self.lanes.iter_mut().zip(value.lanes) {
            *lane += addend;
        }
    }
}

#[inline(always)]
pub(super) fn accumulate_four_pair(
    weights0: &[f32],
    weights1: &[f32],
    source: [&[f32]; 4],
    sums0: &mut [Output; 4],
    sums1: &mut [Output; 4],
) {
    debug_assert_eq!(weights0.len() / 8, source[0].len());
    debug_assert_eq!(weights1.len(), weights0.len());
    #[cfg(target_arch = "aarch64")]
    unsafe {
        use std::arch::aarch64::*;
        let mut a0l = vld1q_f32(sums0[0].lanes.as_ptr());
        let mut a0h = vld1q_f32(sums0[0].lanes.as_ptr().add(4));
        let mut a1l = vld1q_f32(sums0[1].lanes.as_ptr());
        let mut a1h = vld1q_f32(sums0[1].lanes.as_ptr().add(4));
        let mut a2l = vld1q_f32(sums0[2].lanes.as_ptr());
        let mut a2h = vld1q_f32(sums0[2].lanes.as_ptr().add(4));
        let mut a3l = vld1q_f32(sums0[3].lanes.as_ptr());
        let mut a3h = vld1q_f32(sums0[3].lanes.as_ptr().add(4));
        let mut b0l = vld1q_f32(sums1[0].lanes.as_ptr());
        let mut b0h = vld1q_f32(sums1[0].lanes.as_ptr().add(4));
        let mut b1l = vld1q_f32(sums1[1].lanes.as_ptr());
        let mut b1h = vld1q_f32(sums1[1].lanes.as_ptr().add(4));
        let mut b2l = vld1q_f32(sums1[2].lanes.as_ptr());
        let mut b2h = vld1q_f32(sums1[2].lanes.as_ptr().add(4));
        let mut b3l = vld1q_f32(sums1[3].lanes.as_ptr());
        let mut b3h = vld1q_f32(sums1[3].lanes.as_ptr().add(4));
        let p0 = weights0.as_ptr();
        let p1 = weights1.as_ptr();
        for index in 0..source[0].len() {
            let wa0 = vld1q_f32(p0.add(index * 8));
            let wa1 = vld1q_f32(p0.add(index * 8 + 4));
            let wb0 = vld1q_f32(p1.add(index * 8));
            let wb1 = vld1q_f32(p1.add(index * 8 + 4));
            let s0 = vdupq_n_f32(source[0][index]);
            a0l = vaddq_f32(a0l, vmulq_f32(wa0, s0));
            a0h = vaddq_f32(a0h, vmulq_f32(wa1, s0));
            b0l = vaddq_f32(b0l, vmulq_f32(wb0, s0));
            b0h = vaddq_f32(b0h, vmulq_f32(wb1, s0));
            let s1 = vdupq_n_f32(source[1][index]);
            a1l = vaddq_f32(a1l, vmulq_f32(wa0, s1));
            a1h = vaddq_f32(a1h, vmulq_f32(wa1, s1));
            b1l = vaddq_f32(b1l, vmulq_f32(wb0, s1));
            b1h = vaddq_f32(b1h, vmulq_f32(wb1, s1));
            let s2 = vdupq_n_f32(source[2][index]);
            a2l = vaddq_f32(a2l, vmulq_f32(wa0, s2));
            a2h = vaddq_f32(a2h, vmulq_f32(wa1, s2));
            b2l = vaddq_f32(b2l, vmulq_f32(wb0, s2));
            b2h = vaddq_f32(b2h, vmulq_f32(wb1, s2));
            let s3 = vdupq_n_f32(source[3][index]);
            a3l = vaddq_f32(a3l, vmulq_f32(wa0, s3));
            a3h = vaddq_f32(a3h, vmulq_f32(wa1, s3));
            b3l = vaddq_f32(b3l, vmulq_f32(wb0, s3));
            b3h = vaddq_f32(b3h, vmulq_f32(wb1, s3));
        }
        vst1q_f32(sums0[0].lanes.as_mut_ptr(), a0l);
        vst1q_f32(sums0[0].lanes.as_mut_ptr().add(4), a0h);
        vst1q_f32(sums0[1].lanes.as_mut_ptr(), a1l);
        vst1q_f32(sums0[1].lanes.as_mut_ptr().add(4), a1h);
        vst1q_f32(sums0[2].lanes.as_mut_ptr(), a2l);
        vst1q_f32(sums0[2].lanes.as_mut_ptr().add(4), a2h);
        vst1q_f32(sums0[3].lanes.as_mut_ptr(), a3l);
        vst1q_f32(sums0[3].lanes.as_mut_ptr().add(4), a3h);
        vst1q_f32(sums1[0].lanes.as_mut_ptr(), b0l);
        vst1q_f32(sums1[0].lanes.as_mut_ptr().add(4), b0h);
        vst1q_f32(sums1[1].lanes.as_mut_ptr(), b1l);
        vst1q_f32(sums1[1].lanes.as_mut_ptr().add(4), b1h);
        vst1q_f32(sums1[2].lanes.as_mut_ptr(), b2l);
        vst1q_f32(sums1[2].lanes.as_mut_ptr().add(4), b2h);
        vst1q_f32(sums1[3].lanes.as_mut_ptr(), b3l);
        vst1q_f32(sums1[3].lanes.as_mut_ptr().add(4), b3h);
    }
    #[cfg(not(target_arch = "aarch64"))]
    {
        for (index, row0) in weights0.as_chunks::<8>().0.iter().enumerate() {
            let row1 = weights1.as_chunks::<8>().0[index];
            for frame in 0..4 {
                let sample0 = source[frame][index];
                for (lane, (&weight0, &weight1)) in row0.iter().zip(row1).enumerate() {
                    sums0[frame].lanes[lane] += weight0 * sample0;
                    sums1[frame].lanes[lane] += weight1 * sample0;
                }
            }
        }
    }
}

#[inline(always)]
pub(super) fn accumulate_one(weights: &[f32], source: &[f32], sum: &mut Output) {
    debug_assert_eq!(weights.len() / 8, source.len());
    #[cfg(target_arch = "aarch64")]
    unsafe {
        use std::arch::aarch64::*;
        let mut low = vld1q_f32(sum.lanes.as_ptr());
        let mut high = vld1q_f32(sum.lanes.as_ptr().add(4));
        let weights = weights.as_ptr();
        for (index, &sample) in source.iter().enumerate() {
            let weight = weights.add(index * 8);
            let sample = vdupq_n_f32(sample);
            low = vaddq_f32(low, vmulq_f32(vld1q_f32(weight), sample));
            high = vaddq_f32(high, vmulq_f32(vld1q_f32(weight.add(4)), sample));
        }
        vst1q_f32(sum.lanes.as_mut_ptr(), low);
        vst1q_f32(sum.lanes.as_mut_ptr().add(4), high);
    }
    #[cfg(not(target_arch = "aarch64"))]
    for (weights, &sample) in weights.as_chunks::<8>().0.iter().zip(source) {
        for (lane, &weight) in sum.lanes.iter_mut().zip(weights) {
            *lane += weight * sample;
        }
    }
}

pub(super) fn accumulate_one_pair(
    weights0: &[f32],
    weights1: &[f32],
    source: &[f32],
    sum0: &mut Output,
    sum1: &mut Output,
) {
    debug_assert_eq!(weights0.len() / 8, source.len());
    debug_assert_eq!(weights1.len(), weights0.len());
    #[cfg(target_arch = "aarch64")]
    unsafe {
        use std::arch::aarch64::*;
        let mut a_low = vld1q_f32(sum0.lanes.as_ptr());
        let mut a_high = vld1q_f32(sum0.lanes.as_ptr().add(4));
        let mut b_low = vld1q_f32(sum1.lanes.as_ptr());
        let mut b_high = vld1q_f32(sum1.lanes.as_ptr().add(4));
        let p0 = weights0.as_ptr();
        let p1 = weights1.as_ptr();
        for (index, &sample) in source.iter().enumerate() {
            let sample = vdupq_n_f32(sample);
            a_low = vaddq_f32(a_low, vmulq_f32(vld1q_f32(p0.add(index * 8)), sample));
            a_high = vaddq_f32(
                a_high,
                vmulq_f32(vld1q_f32(p0.add(index * 8 + 4)), sample),
            );
            b_low = vaddq_f32(b_low, vmulq_f32(vld1q_f32(p1.add(index * 8)), sample));
            b_high = vaddq_f32(
                b_high,
                vmulq_f32(vld1q_f32(p1.add(index * 8 + 4)), sample),
            );
        }
        vst1q_f32(sum0.lanes.as_mut_ptr(), a_low);
        vst1q_f32(sum0.lanes.as_mut_ptr().add(4), a_high);
        vst1q_f32(sum1.lanes.as_mut_ptr(), b_low);
        vst1q_f32(sum1.lanes.as_mut_ptr().add(4), b_high);
    }
    #[cfg(not(target_arch = "aarch64"))]
    {
        accumulate_one(weights0, source, sum0);
        accumulate_one(weights1, source, sum1);
    }
}

#[inline(always)]
pub(super) fn accumulate_four(weights: &[f32], source: [&[f32]; 4], sums: &mut [Output; 4]) {
    debug_assert!(source.iter().all(|row| row.len() == weights.len() / 8));
    #[cfg(target_arch = "aarch64")]
    unsafe {
        use std::arch::aarch64::*;
        let zero = vdupq_n_f32(0.0);
        let mut low = [zero; 4];
        let mut high = [zero; 4];
        for (frame, sum) in sums.iter().enumerate() {
            low[frame] = vld1q_f32(sum.lanes.as_ptr());
            high[frame] = vld1q_f32(sum.lanes.as_ptr().add(4));
        }
        let weights = weights.as_ptr();
        for index in 0..source[0].len() {
            let weight = weights.add(index * 8);
            let w0 = vld1q_f32(weight);
            let w1 = vld1q_f32(weight.add(4));
            for frame in 0..4 {
                let sample = vdupq_n_f32(source[frame][index]);
                low[frame] = vaddq_f32(low[frame], vmulq_f32(w0, sample));
                high[frame] = vaddq_f32(high[frame], vmulq_f32(w1, sample));
            }
        }
        for (frame, sum) in sums.iter_mut().enumerate() {
            vst1q_f32(sum.lanes.as_mut_ptr(), low[frame]);
            vst1q_f32(sum.lanes.as_mut_ptr().add(4), high[frame]);
        }
    }
    #[cfg(not(target_arch = "aarch64"))]
    for (index, weights) in weights.as_chunks::<8>().0.iter().enumerate() {
        for (row, sum) in sums.iter_mut().enumerate() {
            let sample = source[row][index];
            for (lane, &weight) in sum.lanes.iter_mut().zip(weights) {
                *lane += weight * sample;
            }
        }
    }
}
