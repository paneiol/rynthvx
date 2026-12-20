//! Row-wise RMS normalization with deterministic floating-point rounding.

pub(super) fn normalize(row: &mut [f32], weights: &[f32], epsilon: f32) {
    assert!(!row.is_empty());
    assert_eq!(row.len(), weights.len());
    #[cfg(target_arch = "x86_64")]
    if std::is_x86_feature_detected!("avx") && std::is_x86_feature_detected!("fma") {
        unsafe { avx::normalize(row, weights, epsilon) };
        return;
    }
    #[cfg(target_arch = "aarch64")]
    if std::arch::is_aarch64_feature_detected!("neon") {
        unsafe { neon::normalize(row, weights, epsilon) };
        return;
    }
    let vector_end = row.len() / 8 * 8;
    let mut lanes = [0_f32; 8];
    for block in row[..vector_end].as_chunks::<8>().0 {
        for (sum, value) in lanes.iter_mut().zip(block) {
            *sum = value.mul_add(*value, *sum);
        }
    }
    let mut sum = ((lanes[0] + lanes[4]) + (lanes[1] + lanes[5]))
        + ((lanes[2] + lanes[6]) + (lanes[3] + lanes[7]));
    let mut tail = vector_end;
    if row.len() - tail >= 4 {
        let values = &row[tail..tail + 4];
        sum = (values[0].mul_add(values[0], sum) + values[2] * values[2])
            + (values[1] * values[1] + values[3] * values[3]);
        tail += 4;
    }
    for value in &row[tail..] {
        sum = value.mul_add(*value, sum);
    }
    let scale = inverse_rms(sum / row.len() as f32 + epsilon);
    for (index, (value, weight)) in row.iter_mut().zip(weights).enumerate() {
        *value = if index < vector_end {
            (scale * *weight) * *value
        } else {
            (scale * *value) * *weight
        };
    }
}

fn inverse_rms(mean: f32) -> f32 {
    #[cfg(target_arch = "x86_64")]
    let seed = unsafe {
        use std::arch::x86_64::{_mm_cvtss_f32, _mm_rsqrt_ss, _mm_set_ss};
        _mm_cvtss_f32(_mm_rsqrt_ss(_mm_set_ss(mean)))
    };
    #[cfg(not(target_arch = "x86_64"))]
    let seed = mean.sqrt().recip();
    (mean * seed).mul_add(seed, -3.) * (seed * -0.5)
}

#[cfg(target_arch = "x86_64")]
mod avx {
    use std::arch::x86_64::*;

    #[target_feature(enable = "avx,fma")]
    pub(super) unsafe fn normalize(row: &mut [f32], weights: &[f32], epsilon: f32) {
        unsafe {
            let vector_end = row.len() / 8 * 8;
            let mut accumulated = _mm256_setzero_ps();
            for index in (0..vector_end).step_by(8) {
                let values = _mm256_loadu_ps(row.as_ptr().add(index));
                accumulated = _mm256_fmadd_ps(values, values, accumulated);
            }
            let halves = _mm_add_ps(
                _mm256_castps256_ps128(accumulated),
                _mm256_extractf128_ps(accumulated, 1),
            );
            let pairs = _mm_hadd_ps(halves, halves);
            let mut sum = _mm_cvtss_f32(_mm_hadd_ps(pairs, pairs));
            let mut tail = vector_end;
            if row.len() - tail >= 4 {
                let values = _mm_loadu_ps(row.as_ptr().add(tail));
                let accumulated = _mm_fmadd_ps(values, values, _mm_set_ss(sum));
                let pairs = _mm_add_ps(accumulated, _mm_movehl_ps(accumulated, accumulated));
                sum = _mm_cvtss_f32(_mm_add_ss(pairs, _mm_movehdup_ps(pairs)));
                tail += 4;
            }
            for value in &row[tail..] {
                sum = value.mul_add(*value, sum);
            }
            let scale = super::inverse_rms(sum / row.len() as f32 + epsilon);
            let scale_vector = _mm256_set1_ps(scale);
            for index in (0..vector_end).step_by(8) {
                let weight = _mm256_loadu_ps(weights.as_ptr().add(index));
                let values = _mm256_loadu_ps(row.as_ptr().add(index));
                let scaled_weight = _mm256_mul_ps(scale_vector, weight);
                _mm256_storeu_ps(
                    row.as_mut_ptr().add(index),
                    _mm256_mul_ps(scaled_weight, values),
                );
            }
            for (value, weight) in row[vector_end..].iter_mut().zip(&weights[vector_end..]) {
                *value = (scale * *value) * *weight;
            }
        }
    }
}

#[cfg(target_arch = "aarch64")]
mod neon {
    use std::arch::aarch64::*;

    #[inline]
    pub(super) unsafe fn normalize(row: &mut [f32], weights: &[f32], epsilon: f32) {
        unsafe {
            let vector_end = row.len() / 8 * 8;
            let mut low = vdupq_n_f32(0.);
            let mut high = vdupq_n_f32(0.);
            let mut index = 0;
            while index < vector_end {
                let first = vld1q_f32(row.as_ptr().add(index));
                let second = vld1q_f32(row.as_ptr().add(index + 4));
                low = vfmaq_f32(low, first, first);
                high = vfmaq_f32(high, second, second);
                index += 8;
            }
            // Same reduction order as the scalar/AVX path:
            // ((l0+l4)+(l1+l5)) + ((l2+l6)+(l3+l7)).
            let halves = vaddq_f32(low, high);
            let pairs = vpaddq_f32(halves, halves);
            let mut sum = vgetq_lane_f32(pairs, 0) + vgetq_lane_f32(pairs, 1);
            let mut tail = vector_end;
            if row.len() - tail >= 4 {
                let values = &row[tail..tail + 4];
                sum = (values[0].mul_add(values[0], sum) + values[2] * values[2])
                    + (values[1] * values[1] + values[3] * values[3]);
                tail += 4;
            }
            for value in &row[tail..] {
                sum = value.mul_add(*value, sum);
            }
            let scale = super::inverse_rms(sum / row.len() as f32 + epsilon);
            let scale_vector = vdupq_n_f32(scale);
            let mut index = 0;
            while index < vector_end {
                let weight_low = vld1q_f32(weights.as_ptr().add(index));
                let weight_high = vld1q_f32(weights.as_ptr().add(index + 4));
                let value_low = vld1q_f32(row.as_ptr().add(index));
                let value_high = vld1q_f32(row.as_ptr().add(index + 4));
                let scaled_low = vmulq_f32(vmulq_f32(scale_vector, weight_low), value_low);
                let scaled_high = vmulq_f32(vmulq_f32(scale_vector, weight_high), value_high);
                vst1q_f32(row.as_mut_ptr().add(index), scaled_low);
                vst1q_f32(row.as_mut_ptr().add(index + 4), scaled_high);
                index += 8;
            }
            for (value, weight) in row[vector_end..].iter_mut().zip(&weights[vector_end..]) {
                *value = (scale * *value) * *weight;
            }
        }
    }
}
