//! PoC-2: exact one-sided Poisson confidence bounds in integer fixed-point arithmetic, for the
//! `Plotted` and `Recoverable` rules of AIP-6 Section 5.4.3. `no_std`, no floating point.
//!
//! The lower `1 − ε` confidence bound of a Poisson mean from `k` observations is Garwood's
//! `λ_L(k) = ½ χ²_{2k}(ε)`, the `λ` at which `P(Poisson(λ) ≥ k) = ε`. Because that tail grows with
//! `λ`, `λ_L(k) ≥ λ₀` exactly when `P(Poisson(λ₀) ≥ k) ≤ ε`. The rules only ever ask whether a
//! lower bound clears a threshold, so [`poisson_tail_at_most`] decides that inequality directly,
//! summing the exact upper tail from `k` and stopping as soon as a rigorous bound on the rest
//! settles the comparison. The only error is the fixed-point error of the first term (relative
//! error below `2^-30`, which is added to it, so the test errs towards failing), so it agrees
//! with the exact bound except within that margin of the threshold.
//!
//! Numbers are Q64.64: a `u128` (or `i128`) `x` stands for `x / 2^64`.

use sp_runtime::Rounding;
use sp_runtime::helpers_128bit::multiply_by_rational_with_rounding;

/// `1.0` in Q64.64
pub const ONE: u128 = 1 << 64;
/// `ln 2` in Q64.64
const LN_2: u128 = 12_786_308_645_202_655_659;
/// `log2 e` in Q64.64
const LOG2_E: u128 = 26_613_026_195_688_644_983;
/// `½ ln(2π)` in Q64.64
const HALF_LN_2PI: u128 = 16_951_423_941_496_644_916;
/// Most tail terms summed before giving up (the test then fails, which is conservative). The
/// comparison is settled after a few standard deviations' worth of terms, about `√λ`: 8,192
/// covers `λ` up to about 4 million near the threshold, and far more away from it.
pub const MAX_TAIL_TERMS: u64 = 1 << 13;

/// `a · b / c`, rounded as asked, saturating at `u128::MAX`.
fn mul_div(a: u128, b: u128, c: u128, rounding: Rounding) -> u128 {
    multiply_by_rational_with_rounding(a, b, c, rounding).unwrap_or(u128::MAX)
}

/// `a · b` for Q64.64 `a` and `b`, rounded down.
fn mul_q(a: u128, b: u128) -> u128 {
    mul_div(a, b, ONE, Rounding::Down)
}

/// `log2(x / 2^64)` in Q64.64 for `x > 0`, by the binary digit-by-digit method; error below
/// `2^-61`.
pub fn log2_q64(x: u128) -> i128 {
    debug_assert!(x > 0);
    let msb = 127 - i128::from(x.leading_zeros());
    let integer = msb - 64;
    // Normalize to y in [1, 2), scaled by 2^62 so that y^2 fits in u128
    let mut y = if msb >= 62 {
        x >> (msb - 62)
    } else {
        x << (62 - msb)
    };
    let mut result = integer * ONE as i128;
    let mut bit = (ONE >> 1) as i128;
    for _ in 0..62 {
        y = (y * y) >> 62;
        if y >= 2 << 62 {
            y >>= 1;
            result += bit;
        }
        bit >>= 1;
    }
    result
}

/// Signed Q64.64 times unsigned Q64.64.
fn mul_signed(a: i128, b: u128) -> i128 {
    let product = mul_q(a.unsigned_abs(), b) as i128;
    if a < 0 { -product } else { product }
}

/// `ln(x / 2^64)` in Q64.64 for `x > 0`.
pub fn ln_q64(x: u128) -> i128 {
    mul_signed(log2_q64(x), LN_2)
}

/// `ln n` in Q64.64 for an integer `n ≥ 1` below `2^63`.
fn ln_int(n: u64) -> i128 {
    // log2(n · 2^64 / 2^64)
    ln_q64(u128::from(n) << 64)
}

/// `ln k!` in Q64.64: exact product below 21, Stirling's series above (error below `10^-12`).
fn ln_factorial(k: u32) -> i128 {
    let k = u64::from(k);
    if k <= 20 {
        let factorial = (2..=k).product::<u64>();
        return ln_int(factorial.max(1));
    }
    let ln_k = ln_int(k);
    let k_q = (u128::from(k) << 64) as i128;
    // k ln k − k + ½ ln(2π) + ½ ln k + 1/(12k) − 1/(360k³) + 1/(1260k⁵)
    let k = i128::from(k);
    let mut ln = k * ln_k - k_q + HALF_LN_2PI as i128 + ln_k / 2 + ONE as i128 / (12 * k);
    // The next terms are below 10^-19 from k = 2^20 on
    if k < 1 << 20 {
        let k3 = k * k * k;
        ln = ln - ONE as i128 / (360 * k3) + ONE as i128 / (1260 * k3 * k * k);
    }
    ln
}

/// `e^y` in Q64.64 for `y ≤ 0` (Q64.64), rounded up by a relative `2^-40` at most.
fn exp_neg_q64(y: i128) -> u128 {
    debug_assert!(y <= 0);
    // e^y = 2^(y log2 e) = 2^-(n + f), n integer, f in [0, 1)
    let z = mul_q(y.unsigned_abs(), LOG2_E);
    let n = z >> 64;
    if n >= 127 {
        return 0;
    }
    let f = z & (ONE - 1);
    // 2^-f = e^-(f ln 2), f ln 2 in [0, 0.7): alternating Taylor series
    let x = mul_q(f, LN_2) as i128;
    let mut term = ONE as i128;
    let mut sum = ONE as i128;
    let mut i = 1i128;
    while term != 0 {
        term = -mul_signed(term, x as u128) / i;
        sum += term;
        i += 1;
    }
    // Round up by 2^-40 relative to absorb the truncations above
    let value = (sum.max(0) as u128) >> n;
    value.saturating_add((value >> 40) + 1)
}

/// Whether `P(Poisson(λ) ≥ k) ≤ ε` for `λ` and `ε` in Q64.64. Decided on an upper bound of the
/// tail (it never passes where the exact tail exceeds `ε` by more than a relative `2^-30`).
///
/// Equivalently: the Garwood lower `1 − ε` confidence bound of a Poisson mean from `k`
/// observations is at least `λ`.
pub fn poisson_tail_at_most(k: u32, lambda: u128, epsilon: u128) -> bool {
    poisson_tail_at_most_counted(k, lambda, epsilon).0
}

/// [`poisson_tail_at_most`] and the number of tail terms it summed (at most
/// [`MAX_TAIL_TERMS`]), for weighing.
pub fn poisson_tail_at_most_counted(k: u32, lambda: u128, epsilon: u128) -> (bool, u64) {
    poisson_tail_at_most_limited(k, lambda, epsilon, MAX_TAIL_TERMS)
}

/// [`poisson_tail_at_most_counted`] summing at most `max_terms` tail terms (the benchmark of the
/// per-term cost runs it with fewer than [`MAX_TAIL_TERMS`]).
pub(crate) fn poisson_tail_at_most_limited(
    k: u32,
    lambda: u128,
    epsilon: u128,
    max_terms: u64,
) -> (bool, u64) {
    if k == 0 {
        // P(X ≥ 0) = 1
        return (epsilon >= ONE, 0);
    }
    if lambda == 0 {
        // P(X ≥ k) = 0
        return (true, 0);
    }
    // At or below the mean the tail is at least about a quarter, far above any ε we use
    if lambda >= u128::from(k) << 64 {
        return (epsilon >= ONE, 0);
    }
    // ln t_k = −λ + k ln λ − ln k!, with t_k = P(X = k)
    let ln_term = i128::from(k) * ln_q64(lambda) - lambda as i128 - ln_factorial(k);
    // Terms decrease from k on, since k > λ
    let mut term = exp_neg_q64(ln_term.min(0));
    // The first term's error (from ln and exp) is far below 2^-30 relative; add that margin
    term = term.saturating_add((term >> 30) + 1);
    let mut sum = 0u128;
    for (terms, i) in (1..).zip((u64::from(k)..).take(max_terms as usize)) {
        sum = sum.saturating_add(term);
        if sum > epsilon {
            return (false, terms);
        }
        // Ratio to the next term, λ/(i+1) < 1, falls with i, so the rest after `term` is at most
        // term · r / (1 − r) = term · λ / (i + 1 − λ)
        let next_index = (u128::from(i) + 1) << 64;
        let rest = mul_div(term, lambda, next_index - lambda, Rounding::Up);
        if sum.saturating_add(rest) <= epsilon {
            return (true, terms);
        }
        term = mul_div(term, lambda, next_index, Rounding::Up);
    }
    (false, max_terms)
}

/// Whether the lower `1 − ε` confidence bound of a relative rate `count / mean` is at least
/// `ratio` (a fraction `(numerator, denominator)`): `P(Poisson(ratio · mean) ≥ count) ≤ ε`. A zero
/// mean never passes (no expectation, no evidence).
pub fn lower_bound_at_least(count: u32, mean: u128, ratio: (u64, u64), epsilon: u128) -> bool {
    lower_bound_at_least_counted(count, mean, ratio, epsilon).0
}

/// [`lower_bound_at_least`] and the number of tail terms summed.
pub fn lower_bound_at_least_counted(
    count: u32,
    mean: u128,
    ratio: (u64, u64),
    epsilon: u128,
) -> (bool, u64) {
    if mean == 0 || ratio.1 == 0 {
        return (false, 0);
    }
    let lambda = mul_div(mean, u128::from(ratio.0), u128::from(ratio.1), Rounding::Up);
    poisson_tail_at_most_counted(count, lambda, epsilon)
}

/// `n / d` in Q64.64, rounded down.
pub const fn fraction_q64(n: u64, d: u64) -> u128 {
    ((n as u128) << 64) / d as u128
}
