//! Statistical distributions, their inverses, and the LINEST/LINESTX regressions.
//!
//! The numerics are self-contained: a Lanczos log-gamma, the regularized incomplete gamma and
//! beta functions (series/continued fractions), `erf`/`erfc`, the normal CDF and its inverse
//! (Acklam rational approximation refined with Halley steps) and monotone inversion by bisection
//! with a bounded iteration count. Every loop is bounded and every domain check mirrors the
//! documented Excel behavior; invalid inputs return [`EvalError`], never NaN or infinity.
//!
//! `LINEST`/`LINESTX` return the documented single-row table with `Slope1..SlopeN`, `Intercept`
//! and the regression statistics columns. A statistic that is undefined for the data (for
//! example the intercept standard error when `const` is FALSE) is returned as BLANK, which is the
//! closest representable value: the evaluator's scalar model has no error-cell variant.

use std::collections::BTreeMap;
use std::f64::consts::{PI, SQRT_2};

use super::super::support::{args as make_args, eval_all, frame_for_at, table_fingerprint};
use super::*;

// ---------------------------------------------------------------------------------------------
// Dispatch
// ---------------------------------------------------------------------------------------------

pub(crate) fn call(ev: &Evaluator<'_>, name: &str, args: &[BoundExpr], ctx: &mut Context) -> Option<Result<Scalar, EvalError>> {
    let upper = name.to_ascii_uppercase();
    let result = match upper.as_str() {
        "BETA.DIST" => beta_dist(ev, args, ctx),
        "BETA.INV" => beta_inv(ev, args, ctx),
        "CHISQ.DIST" => chisq_dist(ev, args, ctx),
        "CHISQ.DIST.RT" => chisq_dist_rt(ev, args, ctx),
        "CHISQ.INV" => chisq_inv(ev, args, ctx),
        "CHISQ.INV.RT" => chisq_inv_rt(ev, args, ctx),
        "CONFIDENCE.NORM" => confidence_norm(ev, args, ctx),
        "CONFIDENCE.T" => confidence_t(ev, args, ctx),
        "EXPON.DIST" => expon_dist(ev, args, ctx),
        "NORM.DIST" => norm_dist(ev, args, ctx),
        "NORM.INV" => norm_inv_fn(ev, args, ctx),
        "NORM.S.DIST" => norm_s_dist(ev, args, ctx),
        "NORM.S.INV" => norm_s_inv(ev, args, ctx),
        "POISSON.DIST" => poisson_dist(ev, args, ctx),
        "T.DIST" => t_dist(ev, args, ctx),
        "T.DIST.2T" => t_dist_2t(ev, args, ctx),
        "T.DIST.RT" => t_dist_rt(ev, args, ctx),
        "T.INV" => t_inv(ev, args, ctx),
        "T.INV.2T" => t_inv_2t(ev, args, ctx),
        _ => return None,
    };
    Some(result)
}

pub(crate) fn call_table(ev: &Evaluator<'_>, name: &str, args: &[BoundExpr], ctx: &mut Context) -> Option<Result<TableValue, EvalError>> {
    let upper = name.to_ascii_uppercase();
    let result = match upper.as_str() {
        "LINEST" => linest(ev, args, ctx),
        "LINESTX" => linestx(ev, args, ctx),
        _ => return None,
    };
    Some(result)
}

// ---------------------------------------------------------------------------------------------
// Argument helpers
// ---------------------------------------------------------------------------------------------

fn domain(name: &str, message: &str) -> EvalError {
    EvalError::new(format!("{name}: {message}"))
}

fn finite_number(a: &super::super::support::Args<'_>, index: usize) -> Result<f64, EvalError> {
    let value = a.number(index)?;
    if value.is_finite() { Ok(value) } else { Err(EvalError::new(format!("{} argument {} must be a finite number", a.name, index + 1))) }
}

/// An optional bound (`A`/`B` in the beta functions). A BLANK bound is an error: the catalog
/// documents that omitting the argument and passing BLANK are different.
fn optional_bound(a: &super::super::support::Args<'_>, index: usize, default: f64) -> Result<f64, EvalError> {
    match a.optional(index) {
        None => Ok(default),
        Some(value) if value.is_blank() => Err(EvalError::new(format!("{} argument {} cannot be BLANK", a.name, index + 1))),
        Some(value) => {
            let number = value.to_number().ok_or_else(|| EvalError::new(format!("{} argument {} must be numeric", a.name, index + 1)))?;
            if number.is_finite() { Ok(number) } else { Err(EvalError::new(format!("{} argument {} must be a finite number", a.name, index + 1))) }
        }
    }
}

fn decimal(name: &str, value: f64) -> Result<Scalar, EvalError> {
    if value.is_finite() { Ok(Scalar::Decimal(value)) } else { Err(EvalError::new(format!("{name} produced a non-finite result"))) }
}

/// Recognizes the optional `const` argument of `LINEST`/`LINESTX`: a constant Boolean expression
/// (`TRUE`, `FALSE`, `TRUE()`, `FALSE()`, `NOT(TRUE())`, a Boolean `VAR`, ...). Anything
/// referencing a column, measure or table is an X expression/column.
fn const_flag(ev: &Evaluator<'_>, expr: &BoundExpr, ctx: &mut Context) -> Option<bool> {
    if !is_constant_expr(expr) {
        return None;
    }
    match ev.eval(expr, ctx) {
        Ok(Scalar::Boolean(value)) => Some(value),
        _ => None,
    }
}

/// Whether the expression is made only of literals, variables and pure calls/unary/binary
/// operators: a candidate for the optional `const` argument instead of an X expression. A variable
/// is constant too, including inside a call (`NOT(flag)`), so a Boolean `VAR` behaves like its
/// literal.
fn is_constant_expr(expr: &BoundExpr) -> bool {
    match expr {
        BoundExpr::Literal(_) | BoundExpr::Variable { .. } => true,
        BoundExpr::Unary { expr, .. } => is_constant_expr(expr),
        BoundExpr::Binary { left, right, .. } => is_constant_expr(left) && is_constant_expr(right),
        BoundExpr::Call { args, .. } => args.iter().all(is_constant_expr),
        _ => false,
    }
}

/// A numeric model/row value, or `None` when the row must be dropped from a regression.
fn numeric(value: &Scalar) -> Option<f64> {
    if value.is_blank() {
        return None;
    }
    value.to_number().filter(|number| number.is_finite())
}

// ---------------------------------------------------------------------------------------------
// Distributions
// ---------------------------------------------------------------------------------------------

fn beta_dist(ev: &Evaluator<'_>, args: &[BoundExpr], ctx: &mut Context) -> Result<Scalar, EvalError> {
    let values = eval_all(ev, args, ctx)?;
    let a = make_args("BETA.DIST", &values);
    let x = finite_number(&a, 0)?;
    let alpha = finite_number(&a, 1)?;
    let beta = finite_number(&a, 2)?;
    let cumulative = a.boolean(3)?;
    let lo = optional_bound(&a, 4, 0.0)?;
    let hi = optional_bound(&a, 5, 1.0)?;
    if alpha <= 0.0 || beta <= 0.0 {
        return Err(domain("BETA.DIST", "Alpha and Beta must be positive"));
    }
    if lo >= hi {
        return Err(domain("BETA.DIST", "A must be less than B"));
    }
    if x < lo || x > hi {
        return Err(domain("BETA.DIST", "X must lie between A and B"));
    }
    // `hi - lo` can overflow even when both bounds and the result are representable. Halving
    // every endpoint keeps the width finite; density is then divided by that half-width twice.
    let wide = !(hi - lo).is_finite();
    let scale = if wide { hi * 0.5 - lo * 0.5 } else { hi - lo };
    let ratio_log_scale = scale.ln();
    let log_scale = if wide { ratio_log_scale + 2.0_f64.ln() } else { ratio_log_scale };
    let distance = if wide { x * 0.5 - lo * 0.5 } else { x - lo };
    let complement = if wide { hi * 0.5 - x * 0.5 } else { hi - x };
    let z = distance / scale;
    let complement_z = complement / scale;
    // Keep each logarithmic coordinate accurate without forcing subtraction from a rounded tail:
    // near the upper endpoint `1 - z` derives from the accurate complement; near the lower
    // endpoint `log(1 - z)` uses `ln_1p(-z)` so a tiny `z` survives.
    let log_z = if z > 0.5 && complement_z > 0.0 && complement_z < 1.0 {
        (-complement_z).ln_1p()
    } else if distance > 0.0 {
        distance.ln() - ratio_log_scale
    } else {
        f64::NEG_INFINITY
    };
    let log_one_minus_z = if z > 0.0 && z <= 0.5 {
        (-z).ln_1p()
    } else if complement_z > 0.0 && complement_z < 1.0 {
        complement_z.ln()
    } else if complement > 0.0 {
        complement.ln() - ratio_log_scale
    } else {
        f64::NEG_INFINITY
    };
    let at_lo = x == lo;
    let at_hi = x == hi;
    let value = if cumulative {
        if at_lo {
            0.0
        } else if at_hi {
            1.0
        } else if z <= 0.0 {
            // Interior with an underflowed normalized coordinate: I_z(a, b) ~ z^a / (a B(a, b)).
            let scaled = alpha * log_z;
            if scaled == f64::NEG_INFINITY { 0.0 } else { (scaled - alpha.ln() - ln_beta(alpha, beta)).exp().clamp(0.0, 1.0) }
        } else if alpha == 1.0 {
            let log_tail = beta * log_one_minus_z;
            if log_tail.is_nan() || log_tail > 0.0 {
                return Err(domain("BETA.DIST", "the beta cumulative distribution did not converge (non-finite result)"));
            }
            // An overflowing negative log tail gives a cumulative probability of one.
            (-log_tail.exp_m1()).clamp(0.0, 1.0)
        } else if beta == 1.0 {
            (alpha * log_z).exp().clamp(0.0, 1.0)
        } else if z > 0.5 && complement_z > 0.0 && complement_z < 1.0 {
            if alpha.max(beta) > 1.0e6 && alpha.min(beta) > 100.0 {
                return Err(domain("BETA.DIST", "the beta cumulative distribution did not converge (non-finite result)"));
            }
            // Compare in the complementary coordinate so the switch still works when z rounds
            // to one. Below the switch, compute the lower tail directly to avoid cancellation.
            let complement_threshold = (beta + 1.0) / (alpha + beta + 2.0);
            if complement_z <= complement_threshold {
                let tail = reg_inc_beta(complement_z, beta, alpha);
                if !tail.is_finite() {
                    return Err(domain("BETA.DIST", "the beta tail did not converge (non-finite result)"));
                }
                (1.0 - tail.clamp(0.0, 1.0)).clamp(0.0, 1.0)
            } else {
                let log_front = alpha * log_z + beta * log_one_minus_z - ln_beta(alpha, beta);
                let cf = beta_cf_complement(alpha, beta, z, complement_z);
                let value = (log_front + cf.ln() - alpha.ln()).exp();
                if !cf.is_finite() || cf <= 0.0 || !value.is_finite() {
                    return Err(domain("BETA.DIST", "the beta cumulative distribution did not converge (non-finite result)"));
                }
                value.clamp(0.0, 1.0)
            }
        } else if z < 1.0 {
            let value = reg_inc_beta(z, alpha, beta);
            if !value.is_finite() {
                return Err(domain("BETA.DIST", "the beta cumulative distribution did not converge (non-finite result)"));
            }
            value
        } else {
            let tail = (beta * log_one_minus_z - beta.ln() - ln_beta(alpha, beta)).exp();
            (1.0 - tail.clamp(0.0, 1.0)).clamp(0.0, 1.0)
        }
    } else if at_lo {
        if alpha < 1.0 {
            return Err(domain("BETA.DIST", "the density is unbounded at A"));
        }
        if alpha > 1.0 { 0.0 } else { (-ln_beta(alpha, beta) - log_scale).exp() }
    } else if at_hi {
        if beta < 1.0 {
            return Err(domain("BETA.DIST", "the density is unbounded at B"));
        }
        if beta > 1.0 { 0.0 } else { (-ln_beta(alpha, beta) - log_scale).exp() }
    } else {
        let log_density = if alpha >= 1.0e4 && beta >= 1.0e4 && z > 0.0 && z < 1.0 {
            let big = alpha.max(beta);
            let small = alpha.min(beta);
            let ratio = small / big;
            let ln_1pratio = ratio.ln_1p();
            let ln_sum = big.ln() + ln_1pratio;
            let inv_a = 1.0 / alpha;
            let inv_b = 1.0 / beta;
            let inv_sum = (1.0 / big) / (1.0 + ratio);
            let use_complement = complement_z > 0.0 && complement_z < 1.0 && z > 0.5;
            let (ln_z, ln_one_minus_z) = if use_complement { (log_z, log_one_minus_z) } else { (z.ln(), (-z).ln_1p()) };
            // delta = z * (alpha + beta) - alpha = z*beta - (1-z)*alpha, without forming the sum.
            let product = |left: f64, right: f64| {
                let high = left * right;
                (high, left.mul_add(right, -high))
            };
            let (delta_hi, delta_lo) = if use_complement {
                let (pa_hi, pa_lo) = product(complement_z, alpha);
                let (pb_hi, pb_lo) = product(complement_z, beta);
                let (sum_hi, sum_lo) = double_double_sum(pa_hi, pa_lo, pb_hi, pb_lo);
                double_double_sum(beta, 0.0, -sum_hi, -sum_lo)
            } else {
                // `1 - z` is not exact for z < 0.5, so keep its rounding residual and carry it
                // into the compensated product with alpha.
                let (om_hi, om_lo) = two_sum(1.0, -z);
                let (zb_hi, zb_lo) = product(z, beta);
                let (oa_hi, oa_lo) = product(om_hi, alpha);
                let (oa_res_hi, oa_res_lo) = product(om_lo, alpha);
                let (om_alpha_hi, om_alpha_lo) = double_double_sum(oa_hi, oa_lo, oa_res_hi, oa_res_lo);
                double_double_sum(zb_hi, zb_lo, -om_alpha_hi, -om_alpha_lo)
            };
            let delta = delta_hi + delta_lo;
            let ratio_a = delta / alpha;
            let ratio_b = -delta / beta;
            // Near the mean, use f(x)=ln(1+x)-x for both ratios; the linear terms cancel
            // analytically so only the stable quadratic (and higher) terms are multiplied by the
            // large shapes. Away from the mean use ln z/ln1p(-z) plus the stable shape ratio.
            let log_center = if ratio_a.abs() < 0.25 && ratio_b.abs() < 0.25 {
                alpha * ln1p_minus_x(ratio_a) + beta * ln1p_minus_x(ratio_b)
            } else {
                alpha * (ln_z + (beta / alpha).ln_1p()) + beta * (ln_one_minus_z + (alpha / beta).ln_1p())
            };
            log_center - ln_z - ln_one_minus_z - 0.5 * (2.0 * PI).ln() - 0.5 * (ln_sum - alpha.ln() - beta.ln()) - (inv_a + inv_b - inv_sum) / 12.0
                + (inv_a * inv_a * inv_a + inv_b * inv_b * inv_b - inv_sum * inv_sum * inv_sum) / 360.0
        } else {
            (alpha - 1.0) * log_z + (beta - 1.0) * log_one_minus_z - ln_beta(alpha, beta)
        };
        (log_density - log_scale).exp()
    };
    decimal("BETA.DIST", value)
}

fn beta_inv(ev: &Evaluator<'_>, args: &[BoundExpr], ctx: &mut Context) -> Result<Scalar, EvalError> {
    let values = eval_all(ev, args, ctx)?;
    let a = make_args("BETA.INV", &values);
    let probability = finite_number(&a, 0)?;
    let alpha = finite_number(&a, 1)?;
    let beta = finite_number(&a, 2)?;
    let lo = optional_bound(&a, 3, 0.0)?;
    let hi = optional_bound(&a, 4, 1.0)?;
    if alpha <= 0.0 || beta <= 0.0 {
        return Err(domain("BETA.INV", "Alpha and Beta must be positive"));
    }
    if probability <= 0.0 || probability > 1.0 {
        return Err(domain("BETA.INV", "Probability must be greater than 0 and at most 1"));
    }
    if lo >= hi {
        return Err(domain("BETA.INV", "A must be less than B"));
    }
    let z = if probability >= 1.0 {
        1.0
    } else if probability == 0.5 && alpha == beta {
        // Equal shapes are symmetric about 0.5, including beyond the continued-fraction range.
        0.5
    } else if alpha.max(beta) > 1.0e6 && alpha.min(beta) > 100.0 {
        return Err(domain("BETA.INV", "large-shape beta inverse is not accurate without an asymptotic expansion"));
    } else {
        let z = invert(|value| reg_inc_beta(value, alpha, beta), probability, 0.0, 1.0, 1.0);
        if !z.is_finite() {
            return Err(domain("BETA.INV", "the inverse did not converge"));
        }
        z
    };
    // A normalized quantile can underflow to zero while the scaled result is still representable
    // (e.g. BETA.INV(1e-200, 0.5, 1, 0, 1e308)). In the small-z regime
    // I_z(a, b) ~ z^a / (a B(a, b)), which holds to a relative error of about `(beta - 1) * z`;
    // recover log(z) analytically and scale in log space only while that approximation is valid,
    // keeping a positive representable solved root otherwise (`BETA.INV(0.5, 1, 1e308, 0, 1e308)`
    // has `beta * z` near 0.69 and returns 0.6931, not the invalid asymptotic 0.5).
    if probability < 1.0 && z <= f64::MIN_POSITIVE && (beta - 1.0) * z < 1.0e-8 {
        let log_z = (probability.ln() + alpha.ln() + ln_beta(alpha, beta)) / alpha;
        let difference = hi - lo;
        if difference.is_finite() && difference > 0.0 {
            let shift = (log_z + difference.ln()).exp();
            let value = lo + shift;
            if value.is_finite() && value >= lo && value <= hi {
                return decimal("BETA.INV", value);
            }
        }
    }
    // Near the upper bound a rounded `z` cannot represent `1 - z`; solve the reflected beta
    // coordinate `w = 1 - z` directly from I_w(beta, alpha) = 1 - probability. Small
    // probabilities keep the direct solve because `1 - probability` would round to one.
    let complement = 1.0 - probability;
    // The reflected solve needs a complement that still carries precision and a quantile in the
    // upper tail: a tiny probability rounds `1 - probability` toward one and loses the small tail,
    // and a mid-range root is already well resolved by the direct solve.
    let reflected = if probability >= 0.05 && z > 0.5 && (probability >= 0.5 || z > 0.75) && complement < 1.0 {
        let w = invert(|value| reg_inc_beta(value, beta, alpha), complement, 0.0, 1.0, 1.0);
        if !w.is_finite() {
            return Err(domain("BETA.INV", "the inverse did not converge"));
        }
        Some(w)
    } else {
        None
    };
    // A reflected coordinate that underflowed to zero can still scale back into range
    // (`BETA.INV(0.375, 1, 0.00048828125, -1e308, 0)` has w = 0.625^2048). In the small-w regime
    // I_w(beta, alpha) ~ w^beta / (beta B(beta, alpha)); recover log(w) analytically and scale in
    // log space while that approximation is valid.
    if let Some(w) = reflected
        && w <= f64::MIN_POSITIVE
        && (alpha - 1.0) * w < 1.0e-8
        && complement > 0.0
    {
        let log_w = (complement.ln() + beta.ln() + ln_beta(beta, alpha)) / beta;
        let difference = hi - lo;
        if difference.is_finite() && difference > 0.0 {
            let shift = (log_w + difference.ln()).exp();
            let value = hi - shift;
            if value.is_finite() && value >= lo && value <= hi {
                return decimal("BETA.INV", value);
            }
        }
    }
    // `lo + z * (hi - lo)` overflows for wide finite bounds; the convex form stays representable.
    // A subnormal pair rounds one product to zero, so the midpoint uses the exact `midpoint`,
    // which rounds correctly, and probability 1 keeps the exact upper bound. Far-apart bounds also
    // round the subtraction itself: the compensated form adds back the subtraction, product and
    // sum residuals, so `BETA.INV(0.25, 1, 1, -2^53, 27021597764222980)` returns its exact 1.
    let value = if let Some(w) = reflected {
        let difference = hi - lo;
        if !difference.is_finite() {
            hi * (1.0 - w) + lo * w
        } else if difference.abs() < f64::MIN_POSITIVE {
            (-w).mul_add(difference, hi)
        } else {
            let shifted = difference - hi;
            let difference_rounding = (hi - (difference - shifted)) - (lo + shifted);
            let product = (-w) * difference;
            let product_rounding = (-w).mul_add(difference, -product);
            let sum = hi + product;
            let split = sum - hi;
            let sum_rounding = (hi - (sum - split)) + (product - split);
            sum + (sum_rounding + product_rounding + (-w) * difference_rounding)
        }
    } else if z >= 1.0 {
        hi
    } else if z == 0.5 {
        lo.midpoint(hi)
    } else {
        let difference = hi - lo;
        if !difference.is_finite() {
            lo * (1.0 - z) + hi * z
        } else if difference.abs() < f64::MIN_POSITIVE {
            // A subnormal width cannot represent the product's rounding residual at all: keep the
            // single fused rounding so `5e-324 + 0.25 * (1.5e-323 - 5e-324)` rounds to 1e-323.
            z.mul_add(difference, lo)
        } else {
            let shifted = difference - hi;
            let difference_rounding = (hi - (difference - shifted)) - (lo + shifted);
            let product = z * difference;
            let product_rounding = z.mul_add(difference, -product);
            let sum = lo + product;
            let split = sum - lo;
            let sum_rounding = (lo - (sum - split)) + (product - split);
            sum + (sum_rounding + product_rounding + z * difference_rounding)
        }
    };
    decimal("BETA.INV", value)
}

fn chisq_dist(ev: &Evaluator<'_>, args: &[BoundExpr], ctx: &mut Context) -> Result<Scalar, EvalError> {
    let values = eval_all(ev, args, ctx)?;
    let a = make_args("CHISQ.DIST", &values);
    let x = finite_number(&a, 0)?;
    // DAX rounds a non-integer Deg_freedom (as `CHISQ.INV`/`CHISQ.INV.RT` here do).
    let freedom = finite_number(&a, 1)?.round();
    let cumulative = a.boolean(2)?;
    if x < 0.0 {
        return Err(domain("CHISQ.DIST", "X must be non-negative"));
    }
    if !(1.0..=1e10).contains(&freedom) {
        return Err(domain("CHISQ.DIST", "Deg_freedom must be between 1 and 1E10"));
    }
    let value = if cumulative {
        if freedom == 1.0 { erf(x.sqrt() / SQRT_2) } else { reg_gamma_p(freedom / 2.0, x / 2.0) }
    } else if x == 0.0 {
        if freedom < 2.0 {
            return Err(domain("CHISQ.DIST", "the density is unbounded at 0"));
        }
        if freedom == 2.0 { 0.5 } else { 0.0 }
    } else {
        ((freedom / 2.0 - 1.0) * x.ln() - x / 2.0 - (freedom / 2.0) * 2.0f64.ln() - ln_gamma(freedom / 2.0)).exp()
    };
    decimal("CHISQ.DIST", value)
}

fn chisq_dist_rt(ev: &Evaluator<'_>, args: &[BoundExpr], ctx: &mut Context) -> Result<Scalar, EvalError> {
    let values = eval_all(ev, args, ctx)?;
    let a = make_args("CHISQ.DIST.RT", &values);
    let x = finite_number(&a, 0)?;
    // DAX rounds a non-integer Deg_freedom.
    let freedom = finite_number(&a, 1)?.round();
    if x < 0.0 {
        return Err(domain("CHISQ.DIST.RT", "X must be non-negative"));
    }
    if !(1.0..=1e10).contains(&freedom) {
        return Err(domain("CHISQ.DIST.RT", "Deg_freedom must be between 1 and 1E10"));
    }
    decimal("CHISQ.DIST.RT", reg_gamma_q(freedom / 2.0, x / 2.0))
}

fn chisq_inv(ev: &Evaluator<'_>, args: &[BoundExpr], ctx: &mut Context) -> Result<Scalar, EvalError> {
    let values = eval_all(ev, args, ctx)?;
    let a = make_args("CHISQ.INV", &values);
    let probability = finite_number(&a, 0)?;
    let freedom = finite_number(&a, 1)?.round();
    if !(1.0..=1e10).contains(&freedom) {
        return Err(domain("CHISQ.INV", "Deg_freedom must be between 1 and 1E10"));
    }
    if probability < 0.0 || probability >= 1.0 {
        return Err(domain("CHISQ.INV", "Probability must be at least 0 and less than 1"));
    }
    if probability == 0.0 {
        return Ok(Scalar::Decimal(0.0));
    }
    let value = invert(|x| reg_gamma_p(freedom / 2.0, x / 2.0), probability, 0.0, freedom.max(1.0), 1e60);
    if !value.is_finite() {
        return Err(domain("CHISQ.INV", "the inverse did not converge"));
    }
    decimal("CHISQ.INV", value)
}

fn chisq_inv_rt(ev: &Evaluator<'_>, args: &[BoundExpr], ctx: &mut Context) -> Result<Scalar, EvalError> {
    let values = eval_all(ev, args, ctx)?;
    let a = make_args("CHISQ.INV.RT", &values);
    let probability = finite_number(&a, 0)?;
    let freedom = finite_number(&a, 1)?.round();
    if !(1.0..=1e10).contains(&freedom) {
        return Err(domain("CHISQ.INV.RT", "Deg_freedom must be between 1 and 1E10"));
    }
    if probability <= 0.0 || probability > 1.0 {
        return Err(domain("CHISQ.INV.RT", "Probability must be greater than 0 and at most 1"));
    }
    if probability == 1.0 {
        return Ok(Scalar::Decimal(0.0));
    }
    let value = invert(|x| reg_gamma_q(freedom / 2.0, x / 2.0), probability, 0.0, freedom.max(1.0), 1e60);
    if !value.is_finite() {
        return Err(domain("CHISQ.INV.RT", "the inverse did not converge"));
    }
    decimal("CHISQ.INV.RT", value)
}

fn confidence_norm(ev: &Evaluator<'_>, args: &[BoundExpr], ctx: &mut Context) -> Result<Scalar, EvalError> {
    let values = eval_all(ev, args, ctx)?;
    let a = make_args("CONFIDENCE.NORM", &values);
    let alpha = finite_number(&a, 0)?;
    let standard_deviation = finite_number(&a, 1)?;
    let size = finite_number(&a, 2)?.trunc();
    if alpha <= 0.0 || alpha >= 1.0 {
        return Err(domain("CONFIDENCE.NORM", "Alpha must be greater than 0 and less than 1"));
    }
    if standard_deviation <= 0.0 {
        return Err(domain("CONFIDENCE.NORM", "Standard_dev must be positive"));
    }
    if size < 1.0 {
        return Err(domain("CONFIDENCE.NORM", "Size must be at least 1"));
    }
    // A tiny alpha makes `1 - alpha / 2` round to 1.0, which has no inverse: the normal is
    // symmetric, so the upper-tail quantile comes from the lower tail instead. When even the
    // half-probability underflows to zero, derive the quantile from its logarithm.
    let half = alpha / 2.0;
    let quantile = if half > 0.0 { -norm_inv(half) } else { norm_inv_tail_from_log(alpha.ln() - 2.0_f64.ln()) };
    decimal("CONFIDENCE.NORM", confidence_width(quantile, standard_deviation, size))
}

fn confidence_t(ev: &Evaluator<'_>, args: &[BoundExpr], ctx: &mut Context) -> Result<Scalar, EvalError> {
    let values = eval_all(ev, args, ctx)?;
    let a = make_args("CONFIDENCE.T", &values);
    let alpha = finite_number(&a, 0)?;
    let standard_deviation = finite_number(&a, 1)?;
    let size = finite_number(&a, 2)?.trunc();
    if alpha <= 0.0 || alpha >= 1.0 {
        return Err(domain("CONFIDENCE.T", "Alpha must be greater than 0 and less than 1"));
    }
    if standard_deviation <= 0.0 {
        return Err(domain("CONFIDENCE.T", "Standard_dev must be positive"));
    }
    if size < 1.0 {
        return Err(domain("CONFIDENCE.T", "Size must be at least 1"));
    }
    if size == 1.0 {
        return Err(domain("CONFIDENCE.T", "Size must be greater than 1"));
    }
    if size == 2.0 {
        // One degree of freedom is Cauchy with upper-tail quantile cot(pi * alpha / 2), so the
        // width is `standard_deviation * sqrt(2) / (pi * alpha)`. For alpha below the normal
        // range, forming `alpha / 2` or `pi * alpha` rounds as a subnormal (and `5e-324` halves
        // to zero); tan(x) = x to far beyond double precision there, so scale the deviation
        // before dividing by alpha and never form a subnormal intermediate. Near alpha = 1 the
        // t_inv_upper complementary-angle form stays accurate.
        if alpha < 2.0 * f64::MIN_POSITIVE {
            // Divide first when the ratio stays finite, so a subnormal deviation is not rounded
            // to zero by the multiplication; keep the old order when the ratio overflows.
            let ratio = standard_deviation / alpha;
            let width = if ratio.is_finite() {
                ratio * (std::f64::consts::SQRT_2 / PI)
            } else {
                (standard_deviation * (std::f64::consts::SQRT_2 / PI)) / alpha
            };
            return decimal("CONFIDENCE.T", width);
        }
        return decimal("CONFIDENCE.T", confidence_width(t_inv_upper(alpha / 2.0, 1.0), standard_deviation, size));
    }
    let freedom = size - 1.0;
    let quantile = if alpha < 2.0 * f64::MIN_POSITIVE {
        t_inv_upper_log_tail(alpha.ln() - std::f64::consts::LN_2, freedom)
    } else {
        t_inv_upper(alpha / 2.0, freedom)
    };
    decimal("CONFIDENCE.T", confidence_width(quantile, standard_deviation, size))
}

/// `quantile * standard_deviation / sqrt(size)`, scaling the deviation first when the direct
/// product would overflow while keeping the direct path for small inputs.
fn confidence_width(quantile: f64, standard_deviation: f64, size: f64) -> f64 {
    let divisor = size.sqrt();
    if quantile.is_finite() && quantile.abs() > 1.0 && standard_deviation > f64::MAX / quantile.abs() {
        quantile * (standard_deviation / divisor)
    } else {
        quantile * standard_deviation / divisor
    }
}

fn expon_dist(ev: &Evaluator<'_>, args: &[BoundExpr], ctx: &mut Context) -> Result<Scalar, EvalError> {
    let values = eval_all(ev, args, ctx)?;
    let a = make_args("EXPON.DIST", &values);
    let x = finite_number(&a, 0)?;
    let lambda = finite_number(&a, 1)?;
    let cumulative = a.boolean(2)?;
    if x < 0.0 {
        return Err(domain("EXPON.DIST", "X must be non-negative"));
    }
    if lambda <= 0.0 {
        return Err(domain("EXPON.DIST", "Lambda must be positive"));
    }
    decimal(
        "EXPON.DIST",
        if cumulative {
            -(-lambda * x).exp_m1()
        } else {
            // Scale in log space so a large lambda and small x do not underflow before `lambda`
            // is applied to the density.
            (lambda.ln() - lambda * x).exp()
        },
    )
}

fn norm_dist(ev: &Evaluator<'_>, args: &[BoundExpr], ctx: &mut Context) -> Result<Scalar, EvalError> {
    let values = eval_all(ev, args, ctx)?;
    let a = make_args("NORM.DIST", &values);
    let x = finite_number(&a, 0)?;
    let mean = finite_number(&a, 1)?;
    let standard_deviation = finite_number(&a, 2)?;
    let cumulative = a.boolean(3)?;
    if standard_deviation <= 0.0 {
        return Err(domain("NORM.DIST", "Standard_dev must be positive"));
    }
    let delta = x - mean;
    let z = if delta.is_finite() {
        delta / standard_deviation
    } else {
        // Opposite finite extremes overflow the subtraction before dividing; scaling each side
        // first keeps a finite standardized value.
        (x / standard_deviation) - (mean / standard_deviation)
    };
    decimal(
        "NORM.DIST",
        if cumulative {
            norm_cdf(z)
        } else if z.is_finite() {
            // Fold the standard-deviation scale into the log-density before exponentiating:
            // `norm_pdf(z) / sd` underflows to zero when `z` is large and `sd` is tiny even though
            // the scaled density is representable.
            (-(z * z) / 2.0 - 0.5 * (2.0 * PI).ln() - standard_deviation.ln()).exp()
        } else {
            0.0
        },
    )
}

fn norm_inv_fn(ev: &Evaluator<'_>, args: &[BoundExpr], ctx: &mut Context) -> Result<Scalar, EvalError> {
    let values = eval_all(ev, args, ctx)?;
    let a = make_args("NORM.INV", &values);
    let probability = finite_number(&a, 0)?;
    let mean = finite_number(&a, 1)?;
    let standard_deviation = finite_number(&a, 2)?;
    if standard_deviation <= 0.0 {
        return Err(domain("NORM.INV", "Standard_dev must be positive"));
    }
    if probability <= 0.0 || probability >= 1.0 {
        return Err(domain("NORM.INV", "Probability must be greater than 0 and less than 1"));
    }
    decimal("NORM.INV", standard_deviation.mul_add(norm_inv(probability), mean))
}

fn norm_s_dist(ev: &Evaluator<'_>, args: &[BoundExpr], ctx: &mut Context) -> Result<Scalar, EvalError> {
    let values = eval_all(ev, args, ctx)?;
    let a = make_args("NORM.S.DIST", &values);
    let z = finite_number(&a, 0)?;
    let cumulative = a.boolean(1)?;
    decimal("NORM.S.DIST", if cumulative { norm_cdf(z) } else { norm_pdf(z) })
}

fn norm_s_inv(ev: &Evaluator<'_>, args: &[BoundExpr], ctx: &mut Context) -> Result<Scalar, EvalError> {
    let values = eval_all(ev, args, ctx)?;
    let a = make_args("NORM.S.INV", &values);
    let probability = finite_number(&a, 0)?;
    if probability <= 0.0 || probability >= 1.0 {
        return Err(domain("NORM.S.INV", "Probability must be greater than 0 and less than 1"));
    }
    decimal("NORM.S.INV", norm_inv(probability))
}

fn poisson_dist(ev: &Evaluator<'_>, args: &[BoundExpr], ctx: &mut Context) -> Result<Scalar, EvalError> {
    let values = eval_all(ev, args, ctx)?;
    let a = make_args("POISSON.DIST", &values);
    let x = finite_number(&a, 0)?.trunc();
    let mean = finite_number(&a, 1)?;
    let cumulative = a.boolean(2)?;
    if x < 0.0 {
        return Err(domain("POISSON.DIST", "X must be non-negative"));
    }
    if mean < 0.0 {
        return Err(domain("POISSON.DIST", "Mean must be non-negative"));
    }
    let value = if cumulative {
        if mean == 0.0 { 1.0 } else { reg_gamma_q(x + 1.0, mean) }
    } else if mean == 0.0 {
        if x == 0.0 { 1.0 } else { 0.0 }
    } else {
        let density = if x >= 1.0e4 {
            // Poisson deviance form: `x ln(mean/x) + (x - mean) = -x(δ - ln(1+δ))` with
            // `δ = (mean - x)/x`, avoiding the rounding amplification of `mean / x`.
            let delta = (mean - x) / x;
            let deviance = -x * ln1p_minus_x(delta);
            let log_pmf = -deviance - 0.5 * ((2.0 * PI).ln() + x.ln()) - 1.0 / (12.0 * x) + 1.0 / (360.0 * x * x * x);
            log_pmf.exp()
        } else {
            (-mean + x * mean.ln() - ln_gamma(x + 1.0)).exp()
        };
        if density.is_finite() { density } else { 0.0 }
    };
    decimal("POISSON.DIST", value)
}

fn t_dist(ev: &Evaluator<'_>, args: &[BoundExpr], ctx: &mut Context) -> Result<Scalar, EvalError> {
    let values = eval_all(ev, args, ctx)?;
    let a = make_args("T.DIST", &values);
    let x = finite_number(&a, 0)?;
    let freedom = finite_number(&a, 1)?.trunc();
    let cumulative = a.boolean(2)?;
    if freedom < 1.0 {
        return Err(domain("T.DIST", "Deg_freedom must be at least 1"));
    }
    let value = if cumulative { t_cdf(x, freedom) } else { t_pdf(x, freedom) };
    if !value.is_finite() {
        return Err(domain("T.DIST", "the distribution did not converge (non-finite result)"));
    }
    decimal("T.DIST", value)
}

fn t_dist_2t(ev: &Evaluator<'_>, args: &[BoundExpr], ctx: &mut Context) -> Result<Scalar, EvalError> {
    let values = eval_all(ev, args, ctx)?;
    let a = make_args("T.DIST.2T", &values);
    let x = finite_number(&a, 0)?;
    let freedom = finite_number(&a, 1)?.trunc();
    if x < 0.0 {
        return Err(domain("T.DIST.2T", "X must be non-negative"));
    }
    if freedom < 1.0 {
        return Err(domain("T.DIST.2T", "Deg_freedom must be at least 1"));
    }
    decimal("T.DIST.2T", (2.0 * t_upper(x, freedom)).clamp(0.0, 1.0))
}

fn t_dist_rt(ev: &Evaluator<'_>, args: &[BoundExpr], ctx: &mut Context) -> Result<Scalar, EvalError> {
    let values = eval_all(ev, args, ctx)?;
    let a = make_args("T.DIST.RT", &values);
    let x = finite_number(&a, 0)?;
    let freedom = finite_number(&a, 1)?.trunc();
    if freedom < 1.0 {
        return Err(domain("T.DIST.RT", "Deg_freedom must be at least 1"));
    }
    let tail = if x >= 0.0 { t_upper(x, freedom) } else { 1.0 - t_upper(-x, freedom) };
    decimal("T.DIST.RT", tail.clamp(0.0, 1.0))
}

fn t_inv(ev: &Evaluator<'_>, args: &[BoundExpr], ctx: &mut Context) -> Result<Scalar, EvalError> {
    let values = eval_all(ev, args, ctx)?;
    let a = make_args("T.INV", &values);
    let probability = finite_number(&a, 0)?;
    let freedom = finite_number(&a, 1)?.trunc();
    if freedom < 1.0 {
        return Err(domain("T.INV", "Deg_freedom must be at least 1"));
    }
    if probability <= 0.0 || probability >= 1.0 {
        return Err(domain("T.INV", "Probability must be greater than 0 and less than 1"));
    }
    let value = if probability == 0.5 {
        0.0
    } else if probability < f64::MIN_POSITIVE && freedom != 1.0 {
        // A subnormal tail quantizes the rounded upper-tail CDF: invert its logarithm instead,
        // as `T.INV.2T` does. One degree of freedom keeps the exact Cauchy closed form, whose
        // quantile exceeds the log-tail search's 1e300 cap for these tails.
        -t_inv_upper_log_tail(probability.ln(), freedom)
    } else if probability < 0.5 {
        -t_inv_upper(probability, freedom)
    } else {
        t_inv_upper(1.0 - probability, freedom)
    };
    if !value.is_finite() {
        return Err(domain("T.INV", "the inverse did not converge"));
    }
    decimal("T.INV", value)
}

fn t_inv_2t(ev: &Evaluator<'_>, args: &[BoundExpr], ctx: &mut Context) -> Result<Scalar, EvalError> {
    let values = eval_all(ev, args, ctx)?;
    let a = make_args("T.INV.2T", &values);
    let probability = finite_number(&a, 0)?;
    let freedom = finite_number(&a, 1)?.trunc();
    if freedom < 1.0 {
        return Err(domain("T.INV.2T", "Deg_freedom must be at least 1"));
    }
    if probability <= 0.0 || probability > 1.0 {
        return Err(domain("T.INV.2T", "Probability must be greater than 0 and at most 1"));
    }
    if probability == 1.0 {
        return Ok(Scalar::Decimal(0.0));
    }
    let value = if freedom == 1.0 {
        let half = probability / 2.0;
        if half > 0.0 {
            // `t_inv_upper` uses cot(pi*q) in the tail (including subnormal q) and the
            // complementary angle near p = 1, where cot(pi*p/2) loses the small result's digits.
            t_inv_upper(half, 1.0)
        } else {
            // Halving underflowed: log-space cot(pi*p/2) ~ 2/(pi*p).
            let log_q = probability.ln() - std::f64::consts::LN_2;
            (-log_q - PI.ln()).exp()
        }
    } else if probability < 2.0 * f64::MIN_POSITIVE {
        // Halving a subnormal underflows to zero before `t_inv_upper` can solve for the tail; work
        // in log-tail space instead.
        t_inv_upper_log_tail(probability.ln() - std::f64::consts::LN_2, freedom)
    } else {
        t_inv_upper(probability / 2.0, freedom)
    };
    if !value.is_finite() {
        return Err(domain("T.INV.2T", "the inverse did not converge"));
    }
    decimal("T.INV.2T", value)
}

// ---------------------------------------------------------------------------------------------
// LINEST / LINESTX
// ---------------------------------------------------------------------------------------------

struct Fit {
    slopes: Vec<f64>,
    intercept: f64,
    slope_se: Vec<f64>,
    intercept_se: Option<f64>,
    r2: Option<f64>,
    standard_error: f64,
    f: Option<f64>,
    degrees: f64,
    ssreg: f64,
    ssresid: f64,
}

fn linest(ev: &Evaluator<'_>, args: &[BoundExpr], ctx: &mut Context) -> Result<TableValue, EvalError> {
    let name = "LINEST";
    if args.len() < 2 {
        return Err(domain(name, "at least one Y column and one X column are required"));
    }
    let mut end = args.len();
    let mut constant = true;
    if args.len() > 2
        && let Some(value) = args.last().and_then(|expr| const_flag(ev, expr, ctx))
    {
        constant = value;
        end -= 1;
    }
    let mut table_index = None;
    let mut columns = Vec::with_capacity(end);
    for arg in &args[..end] {
        let (table, column) = match arg {
            BoundExpr::Column { table, column } => (*table, *column),
            BoundExpr::UnqualifiedColumn { name: column_name } => {
                let candidates: Vec<(usize, usize)> = ev
                    .model()
                    .tables_with_column(column_name)
                    .into_iter()
                    .filter_map(|table| ev.model().column_index(table, column_name).map(|column| (table, column)))
                    .collect();
                match candidates.as_slice() {
                    [(table, column)] => (*table, *column),
                    [] => return Err(domain(name, "every argument must be a column reference")),
                    _ => return Err(domain(name, "an unqualified column reference is ambiguous; qualify it with its table")),
                }
            }
            _ => return Err(domain(name, "every argument must be a column reference")),
        };
        match table_index {
            None => table_index = Some(table),
            Some(existing) if existing == table => {}
            Some(_) => return Err(domain(name, "all column references must come from the same table")),
        }
        columns.push(column);
    }
    if columns.len() < 2 {
        return Err(domain(name, "at least one X column is required"));
    }
    let table = table_index.ok_or_else(|| domain(name, "no table was found"))?;
    let source = ev.table(table, &ctx.filters);
    let mut y = Vec::new();
    let mut xs = vec![Vec::new(); columns.len() - 1];
    for row in &source.rows {
        let Some(y_value) = row.get(columns[0]).and_then(numeric) else { continue };
        let mut x_values = Vec::with_capacity(columns.len() - 1);
        let mut complete = true;
        for column in &columns[1..] {
            match row.get(*column).and_then(numeric) {
                Some(value) => x_values.push(value),
                None => {
                    complete = false;
                    break;
                }
            }
        }
        if !complete {
            continue;
        }
        y.push(y_value);
        for (target, value) in xs.iter_mut().zip(x_values) {
            target.push(value);
        }
    }
    let fit = regress(&y, &xs, constant)?;
    Ok(linest_table(&fit))
}

fn linestx(ev: &Evaluator<'_>, args: &[BoundExpr], ctx: &mut Context) -> Result<TableValue, EvalError> {
    let name = "LINESTX";
    if args.len() < 3 {
        return Err(domain(name, "a table, a Y expression and at least one X expression are required"));
    }
    let mut end = args.len();
    let mut constant = true;
    if args.len() > 3
        && let Some(value) = args.last().and_then(|expr| const_flag(ev, expr, ctx))
    {
        constant = value;
        end -= 1;
    }
    if end < 3 {
        return Err(domain(name, "at least one X expression is required"));
    }
    let table = ev.eval_table(&args[0], ctx)?;
    let y_expr = &args[1];
    let x_exprs = &args[2..end];
    let mut y = Vec::new();
    let mut xs = vec![Vec::new(); x_exprs.len()];
    let fingerprint = table_fingerprint(&table.rows);
    for (position, row) in table.rows.iter().enumerate() {
        ctx.rows.push(frame_for_at(ev, &table, row, position, fingerprint));
        let mut evaluated = Vec::with_capacity(1 + x_exprs.len());
        let mut failure = None;
        for expr in std::iter::once(y_expr).chain(x_exprs.iter()) {
            match ev.eval(expr, ctx) {
                Ok(value) => evaluated.push(value),
                Err(error) => {
                    failure = Some(error);
                    break;
                }
            }
        }
        ctx.rows.pop();
        if let Some(error) = failure {
            return Err(error);
        }
        let mut values = Vec::with_capacity(evaluated.len());
        let mut complete = true;
        for value in &evaluated {
            match numeric(value) {
                Some(number) => values.push(number),
                None => {
                    complete = false;
                    break;
                }
            }
        }
        if !complete {
            continue;
        }
        y.push(values[0]);
        for (target, value) in xs.iter_mut().zip(&values[1..]) {
            target.push(*value);
        }
    }
    let fit = regress(&y, &xs, constant)?;
    Ok(linest_table(&fit))
}

fn linest_table(fit: &Fit) -> TableValue {
    let mut columns = Vec::new();
    let mut row = Vec::new();
    for (index, slope) in fit.slopes.iter().enumerate() {
        columns.push(TableColumn { name: format!("Slope{}", index + 1) });
        row.push(Scalar::Decimal(*slope));
    }
    columns.push(TableColumn { name: "Intercept".into() });
    row.push(Scalar::Decimal(fit.intercept));
    for (index, error) in fit.slope_se.iter().enumerate() {
        columns.push(TableColumn { name: format!("StandardErrorSlope{}", index + 1) });
        row.push(Scalar::Decimal(*error));
    }
    columns.push(TableColumn { name: "StandardErrorIntercept".into() });
    row.push(fit.intercept_se.map(Scalar::Decimal).unwrap_or(Scalar::Blank));
    columns.push(TableColumn { name: "CoefficientOfDetermination".into() });
    row.push(fit.r2.map(Scalar::Decimal).unwrap_or(Scalar::Blank));
    columns.push(TableColumn { name: "StandardError".into() });
    row.push(Scalar::Decimal(fit.standard_error));
    columns.push(TableColumn { name: "FStatistic".into() });
    row.push(fit.f.map(Scalar::Decimal).unwrap_or(Scalar::Blank));
    columns.push(TableColumn { name: "DegreesOfFreedom".into() });
    row.push(Scalar::Integer(fit.degrees as i64));
    columns.push(TableColumn { name: "RegressionSumOfSquares".into() });
    row.push(Scalar::Decimal(fit.ssreg));
    columns.push(TableColumn { name: "ResidualSumOfSquares".into() });
    row.push(Scalar::Decimal(fit.ssresid));
    TableValue::new(columns, vec![row])
}

/// The mean of shifted values plus the residuals their rounded subtraction lost, summed with
/// Neumaier compensation so cancelling large observations do not erase the small terms.
fn mean_with_residuals(values: &[f64], residuals: &[f64], count: f64) -> f64 {
    let mut sum = 0.0_f64;
    let mut compensation = 0.0_f64;
    for value in values.iter().chain(residuals.iter()) {
        let total = sum + *value;
        compensation += if sum.abs() >= value.abs() { (sum - total) + *value } else { (*value - total) + sum };
        sum = total;
    }
    let total = sum + compensation;
    if total.is_finite() { total / count } else { values.iter().chain(residuals.iter()).map(|value| value / count).sum() }
}

/// Adds `value^2` to a scaled sum-of-squares accumulator, keeping the largest term as the scale so
/// tiny residuals and responses do not underflow their squares to zero.
fn add_scaled_square(scale: &mut f64, scaled: &mut f64, value: f64) {
    let value = value.abs();
    if value == 0.0 {
        return;
    }
    if value > *scale {
        let ratio = *scale / value;
        *scaled = *scaled * ratio * ratio + 1.0;
        *scale = value;
    } else {
        let ratio = value / *scale;
        *scaled += ratio * ratio;
    }
}

/// `(value + residual) - mean` as a double-double: the rounded difference and the residual the
/// subtraction lost, so a large shift does not erase the small part of a centered value.
fn centered_pair(value: f64, residual: f64, mean: f64) -> (f64, f64) {
    let (difference, difference_error) = two_diff(value, mean);
    double_double_sum(difference, difference_error, residual, 0.0)
}

/// Least squares fit with Excel's regression statistics. Collinear X columns are dropped
/// (their slope is 0) so a singular normal-equation matrix still produces a fit.
fn regress(y: &[f64], xs: &[Vec<f64>], constant: bool) -> Result<Fit, EvalError> {
    let k = xs.len();
    let n = y.len();
    if k == 0 || n == 0 {
        return Err(domain("LINEST", "at least one complete observation is required"));
    }
    if xs.iter().any(|column| column.len() != n) {
        return Err(domain("LINEST", "the X and Y values have different lengths"));
    }
    // Center around an observation origin before averaging: large common offsets otherwise round
    // the predictor mean and corrupt every centered cross-product. Fall back to zero origin for
    // an axis whose subtraction would overflow. The subtraction residuals are kept so the mean
    // still contains terms the rounded shift loses (`[1e16, 1, -1e16]` around origin 1).
    let x_origin: Vec<f64> = if constant { xs.iter().map(|column| observation_origin(column)).collect() } else { vec![0.0; k] };
    let y_origin = if constant { observation_origin(y) } else { 0.0 };
    let (shifted_xs, x_errors): (Vec<Vec<f64>>, Vec<Vec<f64>>) = xs
        .iter()
        .zip(&x_origin)
        .map(|(column, origin)| {
            let mut shifted = Vec::with_capacity(column.len());
            let mut errors = Vec::with_capacity(column.len());
            for &value in column {
                let (difference, error) = two_diff(value, *origin);
                shifted.push(difference);
                errors.push(error);
            }
            (shifted, errors)
        })
        .unzip();
    let (shifted_y, y_errors): (Vec<f64>, Vec<f64>) = y.iter().map(|&value| two_diff(value, y_origin)).unzip();
    let xs = shifted_xs.as_slice();
    let y = shifted_y.as_slice();
    let nf = n as f64;
    let x_bar: Vec<f64> =
        if constant { xs.iter().zip(&x_errors).map(|(column, errors)| mean_with_residuals(column, errors, nf)).collect() } else { vec![0.0; k] };
    let y_bar = if constant { mean_with_residuals(y, &y_errors, nf) } else { 0.0 };
    // The centered values keep the rounding residual of the shift: `value - origin` is only
    // exact as a pair, and the mean is a rounded sum of those pairs. Centering with the residual
    // included keeps a term like `1e16 - 1/3` alive, which a single f64 rounds to `1e16`.
    let centered_x: Vec<Vec<(f64, f64)>> = xs
        .iter()
        .zip(&x_errors)
        .enumerate()
        .map(|(column, (values, errors))| {
            let mean = x_bar.get(column).copied().unwrap_or(0.0);
            values.iter().zip(errors).map(|(&value, &error)| centered_pair(value, error, mean)).collect()
        })
        .collect();
    let centered_y: Vec<(f64, f64)> = y.iter().zip(&y_errors).map(|(&value, &error)| centered_pair(value, error, y_bar)).collect();
    let magnitudes: Vec<f64> = centered_x.iter().map(|values| values.iter().map(|&(hi, lo)| (hi + lo).abs()).fold(0.0, f64::max)).collect();
    let mut scales = vec![1.0; k];
    for (column, magnitude) in magnitudes.iter().copied().enumerate() {
        if magnitude.is_finite() && magnitude > 0.0 {
            // Normalize every predictor by its own centered magnitude: the cross-product is then
            // O(1), while multiplying back preserves mixed-magnitude Y contributions that a
            // single global Y scale would flush to zero.
            scales[column] = magnitude;
        }
    }
    let build_normal = |scales: &[f64]| -> (Vec<Vec<f64>>, Vec<ScaledResponse>) {
        let mut xtx = vec![vec![0.0; k]; k];
        let mut xty = vec![ScaledResponse::default(); k];
        for index in 0..n {
            // The centered predictor and response are double-doubles, so the scaled pair keeps
            // both halves: the high parts carry the bulk and the low parts carry what the large
            // shift rounded away.
            let scaled: Vec<(f64, f64)> = centered_x
                .iter()
                .enumerate()
                .map(|(column, values)| {
                    let (hi, lo) = values.get(index).copied().unwrap_or((0.0, 0.0));
                    let scale = scales.get(column).copied().unwrap_or(1.0);
                    (hi / scale, lo / scale)
                })
                .collect();
            let (y_hi, y_lo) = centered_y.get(index).copied().unwrap_or((0.0, 0.0));
            for (i, &(di, dlo)) in scaled.iter().enumerate() {
                if let Some(total) = xty.get_mut(i) {
                    // Keep the response cross-product exponent-aware: a subnormal response times a
                    // fraction-sized normalized predictor (`0.25 * 5e-324`) underflows ordinary
                    // multiplication even though the slope, once the predictor's scale is undone,
                    // is representable. `(1e-230 / 1e100) * 1e150` is `1e-180`, not zero.
                    let (x_hi, x_lo) = centered_x.get(i).and_then(|values| values.get(index)).copied().unwrap_or((0.0, 0.0));
                    let scale = scales.get(i).copied().unwrap_or(1.0);
                    let (mantissa, exponent) = normalized_response_product(x_hi, y_hi, scale);
                    total.add_product(mantissa, exponent);
                    // The product of the two double-doubles keeps its cross terms, so the small
                    // part of a centered value survives the cancellation of the large ones: the
                    // cross-products of `(1, 1e16), (0, 1), (1, -1e16)` cancel exactly without
                    // the `1/3` that the residual carries. Each term is formed on its own so an
                    // extreme magnitude cannot overflow the sum.
                    for (centered, response) in [(x_hi, y_lo), (x_lo, y_hi), (x_lo, y_lo)] {
                        if centered == 0.0 || response == 0.0 {
                            continue;
                        }
                        let (mantissa, exponent) = normalized_response_product(centered, response, scale);
                        total.add_product(mantissa, exponent);
                    }
                }
                for (j, &(dj, dlo_j)) in scaled.iter().enumerate() {
                    if let Some(row) = xtx.get_mut(i)
                        && let Some(value) = row.get_mut(j)
                    {
                        *value += di * dj + di * dlo_j + dlo * dj;
                    }
                }
            }
        }
        (xtx, xty)
    };
    let finite_equations = |xtx: &[Vec<f64>], xty: &[ScaledResponse]| -> bool {
        xty.iter().all(ScaledResponse::is_finite) && xtx.iter().flatten().all(|value| value.is_finite())
    };
    let (mut xtx, mut xty) = build_normal(&scales);
    if !finite_equations(&xtx, &xty) {
        // The raw cross-products overflowed: solve in scaled predictor units so overflow is never
        // mistaken for collinearity, and transform the slopes and their errors back below.
        for (column, magnitude) in magnitudes.iter().copied().enumerate() {
            scales[column] = if magnitude.is_finite() && magnitude > 0.0 { magnitude } else { 1.0 };
        }
        (xtx, xty) = build_normal(&scales);
        if !finite_equations(&xtx, &xty) {
            return Err(domain("LINEST", "the regression produced a non-finite statistic"));
        }
    }
    let (inverse, dropped) = inverse_symmetric(&xtx);
    let slopes: Vec<f64> = (0..k)
        .map(|i| {
            let row = inverse.get(i);
            let scale = scales[i];
            let mut terms: Vec<(f64, i32)> = Vec::with_capacity(k);
            let mut imprecise = false;
            let Some((scale_mantissa, scale_exponent)) = split_power_of_two(scale) else {
                return (0..k)
                    .map(|j| row.and_then(|values| values.get(j)).copied().unwrap_or(0.0) * xty.get(j).map_or(0.0, ScaledResponse::value) / scale)
                    .sum();
            };
            for j in 0..k {
                let factor = row.and_then(|values| values.get(j)).copied().unwrap_or(0.0);
                let Some(cross) = xty.get(j) else { continue };
                if factor == 0.0 || (cross.bins.is_empty() && cross.extra.is_empty()) {
                    continue;
                }
                let Some((factor_mantissa, factor_exponent)) = split_power_of_two(factor) else {
                    imprecise = true;
                    break;
                };
                for (cross_mantissa, cross_exponent) in cross.terms() {
                    let mut mantissa = factor_mantissa * cross_mantissa;
                    let mut exponent = factor_exponent + cross_exponent;
                    if mantissa.abs() >= 2.0 {
                        mantissa *= 0.5;
                        exponent += 1;
                    }
                    terms.push((mantissa, exponent));
                }
            }
            if imprecise {
                return (0..k)
                    .map(|j| row.and_then(|values| values.get(j)).copied().unwrap_or(0.0) * xty.get(j).map_or(0.0, ScaledResponse::value) / scale)
                    .sum();
            }
            if terms.is_empty() {
                return 0.0;
            }
            let mut combined = ScaledResponse::default();
            for (mantissa, exponent) in terms {
                combined.add_product(mantissa, exponent);
            }
            if !combined.is_finite() {
                return f64::NAN;
            }
            let mut quotient = ScaledResponse::default();
            for (mantissa, exponent) in combined.terms() {
                quotient.add_product(mantissa / scale_mantissa, exponent - scale_exponent);
            }
            if !quotient.is_finite() { f64::NAN } else { quotient.value() }
        })
        .collect();
    let scaled_slopes: Vec<f64> = slopes.iter().zip(&scales).map(|(slope, scale)| slope * scale).collect();
    let scaled_means: Vec<f64> = x_bar.iter().zip(&scales).map(|(mean, scale)| mean / scale).collect();
    let intercept_shifted =
        if constant { y_bar - scaled_slopes.iter().zip(&scaled_means).map(|(slope, mean)| slope * mean).sum::<f64>() } else { 0.0 };
    let intercept = if constant {
        let offset = x_origin.iter().zip(&slopes).map(|(origin, slope)| slope * origin).sum::<f64>();
        intercept_shifted + y_origin - offset
    } else {
        0.0
    };
    // Accumulate a scaled residual norm: squaring residuals around 1e-200 underflows to zero even
    // though the standard error is representable, so keep the scale separate from the normalized
    // sum and rebuild the standard error from both.
    let mut residual_scale = 0.0_f64;
    let mut residual_scaled = 0.0_f64;
    let mut regression_scale = 0.0_f64;
    let mut regression_scaled = 0.0_f64;
    let mut total_scale = 0.0_f64;
    let mut total_scaled = 0.0_f64;
    for index in 0..n {
        // The prediction is formed in the centered frame, where the intercept is zero, and every
        // term keeps the residual of its own subtraction: the residual of the fit is then the
        // difference of two centered values, not the difference of two rounded ones.
        let mut predicted_hi = 0.0_f64;
        let mut predicted_lo = 0.0_f64;
        for (column, slope) in slopes.iter().enumerate() {
            let (hi, lo) = centered_x.get(column).and_then(|values| values.get(index)).copied().unwrap_or((0.0, 0.0));
            let product = slope * hi;
            let error = slope.mul_add(hi, -product) + slope * lo;
            let (sum, residual) = two_sum(predicted_hi, product);
            predicted_hi = sum;
            predicted_lo += residual + error;
        }
        let (y_hi, y_lo) = centered_y.get(index).copied().unwrap_or((0.0, 0.0));
        add_scaled_square(&mut residual_scale, &mut residual_scaled, (y_hi - predicted_hi) + (y_lo - predicted_lo));
        let regression_term = predicted_hi + predicted_lo;
        add_scaled_square(&mut regression_scale, &mut regression_scaled, regression_term);
        let total_term = y_hi + y_lo;
        add_scaled_square(&mut total_scale, &mut total_scaled, total_term);
    }
    let ssresid = residual_scale * residual_scale * residual_scaled;
    let ssreg = regression_scale * regression_scale * regression_scaled;
    let fitted = dropped.iter().filter(|dropped| !**dropped).count();
    let used = fitted + usize::from(constant);
    let degrees = nf - used as f64;
    if degrees < 1.0 {
        return Err(domain("LINEST", "not enough observations for the number of X columns"));
    }
    let variance = ssresid / degrees;
    let residual_error = residual_scale * (residual_scaled / degrees).max(0.0).sqrt();
    let ratio_of = |num_scale: f64, num_scaled: f64, den_scale: f64, den_scaled: f64| -> Option<f64> {
        if num_scale <= 0.0 || num_scaled <= 0.0 || den_scale <= 0.0 || den_scaled <= 0.0 {
            return None;
        }
        let scale = num_scale / den_scale;
        let value = scale * scale * (num_scaled / den_scaled);
        value.is_finite().then_some(value)
    };
    let r2 = if total_scaled > 0.0 && total_scale > 0.0 {
        if regression_scaled > 0.0 && regression_scale > 0.0 {
            ratio_of(regression_scale, regression_scaled, total_scale, total_scaled)
        } else {
            Some(0.0)
        }
    } else {
        None
    };
    let f = if residual_scaled > 0.0 && residual_scale > 0.0 && fitted > 0 {
        if regression_scaled > 0.0 && regression_scale > 0.0 {
            ratio_of(regression_scale, regression_scaled, residual_scale, residual_scaled)
                .map(|ratio| ratio * degrees / fitted as f64)
                .and_then(|value| value.is_finite().then_some(value))
        } else {
            Some(0.0)
        }
    } else {
        None
    };
    let slope_se: Vec<f64> = (0..k)
        .map(|i| {
            if dropped.get(i).copied().unwrap_or(true) {
                0.0
            } else {
                let diagonal = inverse.get(i).and_then(|row| row.get(i)).copied().unwrap_or(0.0);
                // Take the square roots separately: the product `diagonal * variance` can overflow
                // even when the standard error itself is representable.
                let root = diagonal.max(0.0).sqrt();
                let residual_root = residual_error;
                let scale = scales.get(i).copied().unwrap_or(1.0);
                if scale > 1.0 { (root / scale) * residual_root } else { root * residual_root / scale }
            }
        })
        .collect();
    let intercept_se = if constant {
        // The standard error belongs to the original intercept at X=0, so use the means before the
        // observation-origin shift.
        let original_means: Vec<f64> = x_bar.iter().zip(&x_origin).zip(&scales).map(|((mean, origin), scale)| (mean + origin) / scale).collect();
        let mut quadratic = 0.0;
        for (i, left) in original_means.iter().enumerate() {
            if dropped.get(i).copied().unwrap_or(true) {
                continue;
            }
            for (j, right) in original_means.iter().enumerate() {
                if dropped.get(j).copied().unwrap_or(true) {
                    continue;
                }
                // Multiply the inverse into the smaller factor first: `left * right` alone can
                // overflow even when the product with the inverse is representable.
                quadratic += left * (right * inverse.get(i).and_then(|row| row.get(j)).copied().unwrap_or(0.0));
            }
        }
        let factor = (1.0 / nf + quadratic).max(0.0);
        let value = residual_error * factor.sqrt();
        value.is_finite().then_some(value)
    } else {
        None
    };
    let finite = slopes.iter().all(|value| value.is_finite())
        && intercept.is_finite()
        && ssreg.is_finite()
        && ssresid.is_finite()
        && variance.is_finite()
        && residual_error.is_finite()
        && slope_se.iter().all(|value| value.is_finite())
        && intercept_se.is_none_or(|value| value.is_finite());
    if !finite {
        return Err(domain("LINEST", "the regression produced a non-finite statistic"));
    }
    Ok(Fit { slopes, intercept, slope_se, intercept_se, r2, standard_error: residual_error, f, degrees, ssreg, ssresid })
}

/// A response cross-product kept as exponent-separated normalized mantissas until the slope is
/// computed: a subnormal response times a fraction-sized normalized predictor underflows ordinary
/// multiplication even though the bounded sum is representable after predictor unscaling. Terms
/// farther apart than f64 precision stay in separate bins so a small term added between two
/// cancelling large terms survives.
#[derive(Clone, Debug, Default)]
struct ScaledResponse {
    bins: BTreeMap<i32, f64>,
    /// Residuals produced when a merge rounded, kept as separate terms until the slope sum.
    extra: Vec<(f64, i32)>,
    non_finite: bool,
}

impl ScaledResponse {
    fn add_product(&mut self, mantissa: f64, exponent: i32) {
        if mantissa == 0.0 {
            return;
        }
        if !mantissa.is_finite() {
            self.non_finite = true;
            return;
        }
        let Some((mut mantissa, shift)) = split_power_of_two(mantissa) else {
            self.non_finite = true;
            return;
        };
        let mut exponent = exponent.saturating_add(shift);
        loop {
            let close = self
                .bins
                .range(exponent.saturating_sub(53)..=exponent.saturating_add(53))
                .map(|(&key, _)| key)
                .min_by_key(|&key| (key - exponent).abs());
            let Some(key) = close else {
                self.bins.insert(exponent, mantissa);
                return;
            };
            let existing = self.bins.remove(&key).unwrap_or(0.0);
            let scaled = scale_power_of_two(mantissa, exponent - key);
            let (sum, residual) = two_sum(existing, scaled);
            if residual != 0.0
                && let Some((residual_mantissa, residual_shift)) = split_power_of_two(residual)
            {
                self.extra.push((residual_mantissa, key.saturating_add(residual_shift)));
            }
            if sum == 0.0 {
                return;
            }
            let Some((normalized, added)) = split_power_of_two(sum) else {
                self.non_finite = true;
                return;
            };
            mantissa = normalized;
            exponent = key.saturating_add(added);
        }
    }

    fn terms(&self) -> impl Iterator<Item = (f64, i32)> + '_ {
        self.bins.iter().map(|(&exponent, &mantissa)| (mantissa, exponent)).chain(self.extra.iter().copied())
    }

    fn is_finite(&self) -> bool {
        !self.non_finite && self.bins.values().all(|value| value.is_finite()) && self.extra.iter().all(|(value, _)| value.is_finite())
    }

    fn value(&self) -> f64 {
        // Combine close terms once more before choosing a scaling exponent: a bin and a residual
        // extra term can be exact opposites that must cancel before a tiny surviving term is
        // scaled relative to the larger exponent.
        let mut normalized = self.clone();
        for _ in 0..64 {
            if normalized.extra.is_empty() {
                break;
            }
            let before: Vec<(f64, i32)> = normalized.terms().collect();
            let mut next = ScaledResponse::default();
            for (mantissa, exponent) in before.iter().copied() {
                next.add_product(mantissa, exponent);
            }
            let after: Vec<(f64, i32)> = next.terms().collect();
            let stable = before == after;
            normalized = next;
            if stable {
                break;
            }
        }
        let Some(top) = normalized.terms().map(|(_, exponent)| exponent).max() else { return 0.0 };
        let mut sum = 0.0_f64;
        let mut compensation = 0.0_f64;
        for (mantissa, exponent) in normalized.terms() {
            let term = scale_power_of_two(mantissa, exponent - top);
            let adjusted = term - compensation;
            let total = sum + adjusted;
            compensation = (total - sum) - adjusted;
            sum = total;
        }
        scale_power_of_two(sum - compensation, top)
    }
}

/// The product `(centered / scale) * response` as a `(mantissa, exponent)` pair, evaluated from
/// the factors' binary exponents so the product survives an underflowing multiply.
fn normalized_response_product(centered: f64, response: f64, scale: f64) -> (f64, i32) {
    match (split_power_of_two(centered), split_power_of_two(response), split_power_of_two(scale)) {
        (Some((centered_mantissa, centered_exponent)), Some((response_mantissa, response_exponent)), Some((scale_mantissa, scale_exponent))) => {
            (centered_mantissa * response_mantissa / scale_mantissa, centered_exponent + response_exponent - scale_exponent)
        }
        // A zero factor contributes nothing; a non-finite one keeps its non-finiteness so the
        // caller's finite check rejects the fit.
        _ => (centered * response / scale, 0),
    }
}

/// Gauss-Jordan inverse of a symmetric positive semi-definite matrix, zeroing collinear columns.
fn inverse_symmetric(matrix: &[Vec<f64>]) -> (Vec<Vec<f64>>, Vec<bool>) {
    let size = matrix.len();
    let mut work = matrix.to_vec();
    let mut inverse = vec![vec![0.0; size]; size];
    for (index, row) in inverse.iter_mut().enumerate() {
        if let Some(value) = row.get_mut(index) {
            *value = 1.0;
        }
    }
    let mut dropped = vec![false; size];
    for pivot_index in 0..size {
        let pivot = work.get(pivot_index).and_then(|row| row.get(pivot_index)).copied().unwrap_or(0.0);
        let scale = matrix.get(pivot_index).and_then(|row| row.get(pivot_index)).copied().unwrap_or(0.0).abs();
        // Collinearity is relative to the predictor's own cross-product. An absolute floor would
        // drop a valid predictor whose units are simply tiny (`X = 0, 1e-151, 2e-151`).
        if pivot.abs() <= 1e-12 * scale || pivot == 0.0 {
            if let Some(flag) = dropped.get_mut(pivot_index) {
                *flag = true;
            }
            for row in &mut work {
                if let Some(value) = row.get_mut(pivot_index) {
                    *value = 0.0;
                }
            }
            if let Some(row) = work.get_mut(pivot_index) {
                row.iter_mut().for_each(|value| *value = 0.0);
            }
            if let Some(row) = inverse.get_mut(pivot_index) {
                row.iter_mut().for_each(|value| *value = 0.0);
            }
            continue;
        }
        let pivot_row: Vec<f64> = work.get(pivot_index).map(|row| row.iter().map(|value| value / pivot).collect()).unwrap_or_default();
        let inverse_row: Vec<f64> = inverse.get(pivot_index).map(|row| row.iter().map(|value| value / pivot).collect()).unwrap_or_default();
        for i in 0..size {
            if i == pivot_index {
                continue;
            }
            let factor = work.get(i).and_then(|row| row.get(pivot_index)).copied().unwrap_or(0.0);
            if factor == 0.0 {
                continue;
            }
            if let Some(row) = work.get_mut(i) {
                for (value, pivot_value) in row.iter_mut().zip(&pivot_row) {
                    *value -= factor * pivot_value;
                }
            }
            if let Some(row) = inverse.get_mut(i) {
                for (value, inverse_value) in row.iter_mut().zip(&inverse_row) {
                    *value -= factor * inverse_value;
                }
            }
        }
        if let Some(row) = work.get_mut(pivot_index) {
            *row = pivot_row;
        }
        if let Some(row) = inverse.get_mut(pivot_index) {
            *row = inverse_row;
        }
    }
    (inverse, dropped)
}

// ---------------------------------------------------------------------------------------------
// Special functions
// ---------------------------------------------------------------------------------------------

const LANCZOS_G: f64 = 7.0;
const LANCZOS: [f64; 9] = [
    0.999_999_999_999_809_9,
    676.520_368_121_885_1,
    -1_259.139_216_722_402_8,
    771.323_428_777_653_1,
    -176.615_029_162_140_6,
    12.507_343_278_686_905,
    -0.138_571_095_265_720_12,
    9.984_369_578_019_572e-6,
    1.505_632_735_149_311_6e-7,
];

/// ln |Γ(x)|. NaN at non-positive integers.
fn ln_gamma(x: f64) -> f64 {
    if !x.is_finite() {
        return f64::NAN;
    }
    if x <= 0.0 && x == x.floor() {
        return f64::NAN;
    }
    if x < 0.5 {
        // `PI * x` is subnormal for a tiny argument, and its sine then keeps only a few bits: the
        // reflection formula `ln pi - ln sin(pi x) - ln Gamma(1 - x)` would lose them. There
        // `sin(pi x) = pi x (1 + O(x^2))` is exact to working precision, so the formula reduces
        // to `-ln x - ln Gamma(1 - x)`.
        if x > 0.0 && x < f64::MIN_POSITIVE / PI {
            return -x.ln() - ln_gamma(1.0 - x);
        }
        let sine = (PI * x).sin().abs();
        // `PI / sine` overflows for a tiny argument even though its logarithm is finite, so the
        // two logarithms are taken separately.
        return PI.ln() - sine.ln() - ln_gamma(1.0 - x);
    }
    if x < 15.0 && x == x.floor() {
        let mut factorial = 1.0;
        let mut factor = 2.0;
        while factor < x {
            factorial *= factor;
            factor += 1.0;
        }
        return factorial.ln();
    }
    let shifted = x - 1.0;
    let mut series = LANCZOS[0];
    let t = shifted + LANCZOS_G + 0.5;
    for (index, coefficient) in LANCZOS.iter().enumerate().skip(1) {
        series += coefficient / (shifted + index as f64);
    }
    0.5 * (2.0 * PI).ln() + (shifted + 0.5) * t.ln() - t + series.ln()
}

fn ln_beta(a: f64, b: f64) -> f64 {
    // `a + b` rounds to the larger shape for extreme values, so the two log-gamma terms cancel
    // to zero. The beta identities B(1, b) = 1/b and B(a, 1) = 1/a are exact and avoid that.
    if a == 0.5 {
        return 0.5 * PI.ln() - ln_gamma_half_ratio(b);
    }
    if b == 0.5 {
        return 0.5 * PI.ln() - ln_gamma_half_ratio(a);
    }
    if a == 1.0 {
        return -b.ln();
    }
    if b == 1.0 {
        return -a.ln();
    }
    // A small integer shape has the exact finite product B(m, b) = (m-1)! / Π_{k=0}^{m-1}(b+k);
    // this remains accurate when b is so large that a + b loses m.
    if a == a.trunc() && a <= 64.0 {
        let terms: f64 = (0..a as usize).map(|k| (b + k as f64).ln()).sum();
        return ln_gamma(a) - terms;
    }
    if b == b.trunc() && b <= 64.0 {
        let terms: f64 = (0..b as usize).map(|k| (a + k as f64).ln()).sum();
        return ln_gamma(b) - terms;
    }
    let (small, big) = if a <= b { (a, b) } else { (b, a) };
    let x = small / big;
    let ln_1px = x.ln_1p();
    let inv_small = 1.0 / small;
    let inv_big = 1.0 / big;
    let inv_sum = inv_big / (1.0 + x);
    // For two large shapes combine the Stirling expansions directly; the log-sum and ratios are
    // computed from `big * (1 + x)` so `a + b` cannot overflow near the f64 maximum.
    if a >= 1.0e4 && b >= 1.0e4 {
        let inv_small3 = inv_small * inv_small * inv_small;
        let inv_big3 = inv_big * inv_big * inv_big;
        let inv_sum3 = inv_sum * inv_sum * inv_sum;
        let inv_small5 = inv_small3 * inv_small * inv_small;
        let inv_big5 = inv_big3 * inv_big * inv_big;
        let inv_sum5 = inv_sum3 * inv_sum * inv_sum;
        return 0.5 * (2.0 * PI).ln()
            + small * (x.ln() - ln_1px)
            + big * (-ln_1px)
            + 0.5 * (ln_1px - small.ln())
            + (inv_small + inv_big - inv_sum) / 12.0
            - (inv_small3 + inv_big3 - inv_sum3) / 360.0
            + (inv_small5 + inv_big5 - inv_sum5) / 1260.0;
    }
    // When one shape is small and the other is huge, factor the large gamma ratio with the
    // Stirling correction so nearly equal log-gamma values never subtract.
    if big >= 1.0e6 && small * 64.0 <= big {
        let ln_sum = big.ln() + ln_1px;
        let inv_big3 = inv_big * inv_big * inv_big;
        let inv_sum3 = inv_sum * inv_sum * inv_sum;
        let inv_big5 = inv_big3 * inv_big * inv_big;
        let inv_sum5 = inv_sum3 * inv_sum * inv_sum;
        let correction = (inv_big - inv_sum) / 12.0 - (inv_big3 - inv_sum3) / 360.0 + (inv_big5 - inv_sum5) / 1260.0;
        return ln_gamma(small) - big * ln1p_minus_x(x) - small * ln_sum + 0.5 * ln_1px + correction;
    }
    let sum = a + b;
    ln_gamma(a) + ln_gamma(b) - ln_gamma(sum)
}

/// Regularized lower incomplete gamma P(a, x).
fn reg_gamma_p(a: f64, x: f64) -> f64 {
    if !a.is_finite() || a <= 0.0 || x.is_nan() || x < 0.0 {
        return f64::NAN;
    }
    if x == 0.0 {
        return 0.0;
    }
    if x.is_infinite() {
        return 1.0;
    }
    if x < a + 1.0 { gamma_series(a, x) } else { 1.0 - gamma_cf(a, x) }
}

/// Regularized upper incomplete gamma Q(a, x) = 1 − P(a, x).
fn reg_gamma_q(a: f64, x: f64) -> f64 {
    if !a.is_finite() || a <= 0.0 || x.is_nan() || x < 0.0 {
        return f64::NAN;
    }
    if x == 0.0 {
        return 1.0;
    }
    if x.is_infinite() {
        return 0.0;
    }
    if x < a + 1.0 { 1.0 - gamma_series(a, x) } else { gamma_cf(a, x) }
}

/// The iteration budget of the gamma series and continued fraction. Near the mean the series
/// needs about `2·sqrt(x)` terms, so a fixed cap truncates a large-shape value: `CHISQ.DIST` with
/// 1e10 degrees of freedom evaluates at `a = x = 5e9` and needs half a million terms. The growth
/// is bounded so a pathological call still terminates.
fn gamma_iterations(x: f64) -> usize {
    10_000usize.saturating_add((16.0 * x.sqrt()) as usize).min(4_000_000)
}

fn gamma_series(a: f64, x: f64) -> f64 {
    let mut ap = a;
    let mut sum = 1.0 / a;
    let mut delta = sum;
    let mut converged = false;
    for _ in 0..gamma_iterations(x) {
        ap += 1.0;
        delta *= x / ap;
        sum += delta;
        if delta.abs() < sum.abs() * 1e-17 {
            converged = true;
            break;
        }
    }
    if !converged {
        // A truncated series is not a probability: report it instead of returning a wrong CDF.
        return f64::NAN;
    }
    sum * (-x + a * x.ln() - ln_gamma(a)).exp()
}

fn gamma_cf(a: f64, x: f64) -> f64 {
    let tiny = 1e-300;
    let mut b = x + 1.0 - a;
    let mut c = 1.0 / tiny;
    let mut d = 1.0 / b;
    let mut h = d;
    let mut converged = false;
    for i in 1..gamma_iterations(x) {
        let index = i as f64;
        let an = -index * (index - a);
        b += 2.0;
        d = an * d + b;
        if d.abs() < tiny {
            d = tiny;
        }
        c = b + an / c;
        if c.abs() < tiny {
            c = tiny;
        }
        d = 1.0 / d;
        let delta = d * c;
        h *= delta;
        if (delta - 1.0).abs() < 4.0 * f64::EPSILON {
            converged = true;
            break;
        }
    }
    if !converged {
        return f64::NAN;
    }
    (-x + a * x.ln() - ln_gamma(a)).exp() * h
}

/// Error function.
fn erf(x: f64) -> f64 {
    if x.is_nan() {
        return f64::NAN;
    }
    if x == 0.0 {
        return 0.0;
    }
    if x.abs() < 0.5 {
        let mut sum = x;
        let mut term = x;
        let square = x * x;
        for n in 1..60 {
            term *= -square / n as f64;
            let add = term / (2 * n + 1) as f64;
            sum += add;
            if add.abs() < 1e-18 * sum.abs() {
                break;
            }
        }
        return sum * 2.0 / PI.sqrt();
    }
    let tail = reg_gamma_p(0.5, x * x);
    if x < 0.0 { -tail } else { tail }
}

/// Complementary error function, accurate in the tails.
fn erfc(x: f64) -> f64 {
    if x.is_nan() {
        return f64::NAN;
    }
    if x.abs() < 0.5 {
        return 1.0 - erf(x);
    }
    if x > 0.0 { reg_gamma_q(0.5, x * x) } else { 1.0 + reg_gamma_p(0.5, x * x) }
}

/// Regularized incomplete beta I_x(a, b).
fn reg_inc_beta(x: f64, a: f64, b: f64) -> f64 {
    if !a.is_finite() || a <= 0.0 || !b.is_finite() || b <= 0.0 || !(0.0..=1.0).contains(&x) {
        return f64::NAN;
    }
    if x == 0.0 {
        return 0.0;
    }
    if x == 1.0 {
        return 1.0;
    }
    if x == 0.5 && a == b {
        return 0.5;
    }
    if a.max(b) > 1.0e6 && a.min(b) > 100.0 {
        return f64::NAN;
    }
    let log_front = -ln_beta(a, b) + a * x.ln() + b * (-x).ln_1p();
    let front = log_front.exp();
    // When the shape normalization underflows into the subnormal range (subnormal shapes), the
    // continued fraction and the shape division carry the exponent: combine those terms in log
    // space before exponentiating. When `1 - x` rounds to one, evaluating the complementary
    // fraction at that rounded endpoint is invalid; evaluate the lower fraction at the original
    // small coordinate instead.
    let threshold = (a + 1.0) / (a + b + 2.0);
    let rounded_endpoint = 1.0 - x == 1.0;
    if x < threshold || (rounded_endpoint && x <= threshold * 2.0) {
        let cf = beta_cf(a, b, x);
        if front >= f64::MIN_POSITIVE { front * cf / a } else { (log_front + cf.ln() - a.ln()).exp() }
    } else {
        let cf = beta_cf_complement(b, a, 1.0 - x, x);
        let value = if front >= f64::MIN_POSITIVE { 1.0 - front * cf / b } else { 1.0 - (log_front + cf.ln() - b.ln()).exp() };
        if rounded_endpoint && (!value.is_finite() || !(0.0..=1.0).contains(&value)) { 1.0 } else { value }
    }
}

fn beta_cf(a: f64, b: f64, x: f64) -> f64 {
    beta_cf_impl(a, b, x, None)
}

fn beta_cf_complement(a: f64, b: f64, x: f64, one_minus: f64) -> f64 {
    beta_cf_impl(a, b, x, Some(one_minus))
}

fn beta_cf_impl(a: f64, b: f64, x: f64, one_minus: Option<f64>) -> f64 {
    let tiny = 1e-300;
    let sum = a + b;
    let a_plus = a + 1.0;
    let a_minus = a - 1.0;
    let mut c = 1.0;
    let mut d = match one_minus {
        Some(complement) => ((1.0 - b) + sum * complement) / a_plus,
        None => 1.0 - sum * x / a_plus,
    };
    if d == 0.0 {
        d = tiny;
    }
    d = 1.0 / d;
    let mut h = d;
    let mut converged = false;
    for m in 1..10_000 {
        let step = m as f64;
        let doubled = 2.0 * step;
        // Form dimensionless ratios before multiplying by `x`: `(a + step) * (sum + step)` overflows
        // for a huge shape even when the product with `x` is small and representable.
        let first = (step / (a_minus + doubled)) * ((b - step) / (a + doubled)) * x;
        let d_offset = first * d;
        let c_offset = first / c;
        d = 1.0 + d_offset;
        if d == 0.0 {
            d = tiny;
        }
        c = 1.0 + c_offset;
        if c == 0.0 {
            c = tiny;
        }
        h *= (1.0 / d) * c;
        let second = -((a + step) / (a + doubled)) * ((sum + step) / (a_plus + doubled)) * x;
        if let Some(complement) = one_minus
            && (second + 1.0).abs() < 0.125
            && d_offset.abs() < 0.125
            && c_offset.abs() < 0.125
        {
            // Near -1, forming the second coefficient before adding 1 loses precision. Write
            // it as -(1 - r)(1 + s)x and keep the first step's offsets from 1 as well.
            let r = step / (a + doubled);
            let s = (b - step - 1.0) / (a_plus + doubled);
            let residual = complement + x * (r - (1.0 - r) * s);
            d = (residual + d_offset) / d;
            c = (residual + c_offset) / c;
        } else {
            d = 1.0 + second * (1.0 / d);
            c = 1.0 + second / c;
        }
        if d == 0.0 {
            d = tiny;
        }
        if c == 0.0 {
            c = tiny;
        }
        d = 1.0 / d;
        let delta = d * c;
        h *= delta;
        if (delta - 1.0).abs() < 4.0 * f64::EPSILON {
            converged = true;
            break;
        }
    }
    if converged { h } else { f64::NAN }
}

/// Standard normal density.
fn norm_pdf(z: f64) -> f64 {
    (-0.5 * z * z).exp() / (2.0 * PI).sqrt()
}

/// Standard normal cumulative distribution.
fn norm_cdf(z: f64) -> f64 {
    0.5 * erfc(-z / SQRT_2)
}

/// Positive `x` with `P(Z < -x) = exp(log_p)` when the probability itself underflowed to zero.
/// Solves `log_p = -x^2 / 2 - ln(x) - ln(2 pi) / 2` by fixed-point iteration.
fn norm_inv_tail_from_log(log_p: f64) -> f64 {
    let mut x = (-2.0 * log_p).max(0.0).sqrt();
    for _ in 0..4 {
        x = (-2.0 * (log_p + 0.5 * (2.0 * PI).ln() + x.ln())).max(0.0).sqrt();
    }
    x
}

/// Inverse of the standard normal CDF.
fn norm_inv(p: f64) -> f64 {
    if !(p > 0.0 && p < 1.0) {
        return f64::NAN;
    }
    const A: [f64; 6] = [
        -3.969_683_028_665_376e1,
        2.209_460_984_245_205e2,
        -2.759_285_104_469_687e2,
        1.383_577_518_672_69e2,
        -3.066_479_806_614_716e1,
        2.506_628_277_459_239,
    ];
    const B: [f64; 5] =
        [-5.447_609_879_822_406e1, 1.615_858_368_580_409e2, -1.556_989_798_598_866e2, 6.680_131_188_771_972e1, -1.328_068_155_288_572e1];
    const C: [f64; 6] = [
        -7.784_894_002_430_293e-3,
        -3.223_964_580_411_365e-1,
        -2.400_758_277_161_838,
        -2.549_732_539_343_734,
        4.374_664_141_464_968,
        2.938_163_982_698_783,
    ];
    const D: [f64; 4] = [7.784_695_709_041_462e-3, 3.224_671_290_700_398e-1, 2.445_134_137_142_996, 3.754_408_661_907_416];
    let low = 0.02425;
    let mut x = if p < low {
        let q = (-2.0 * p.ln()).sqrt();
        (((((C[0] * q + C[1]) * q + C[2]) * q + C[3]) * q + C[4]) * q + C[5]) / ((((D[0] * q + D[1]) * q + D[2]) * q + D[3]) * q + 1.0)
    } else if p <= 1.0 - low {
        let q = p - 0.5;
        let r = q * q;
        (((((A[0] * r + A[1]) * r + A[2]) * r + A[3]) * r + A[4]) * r + A[5]) * q
            / (((((B[0] * r + B[1]) * r + B[2]) * r + B[3]) * r + B[4]) * r + 1.0)
    } else {
        let q = (-2.0 * (1.0 - p).ln()).sqrt();
        -(((((C[0] * q + C[1]) * q + C[2]) * q + C[3]) * q + C[4]) * q + C[5]) / ((((D[0] * q + D[1]) * q + D[2]) * q + D[3]) * q + 1.0)
    };
    for _ in 0..2 {
        let error = norm_cdf(x) - p;
        let u = error * (2.0 * PI).sqrt() * (x * x / 2.0).exp();
        let next = x - u / (1.0 + x * u / 2.0);
        if !next.is_finite() {
            break;
        }
        x = next;
    }
    x
}

/// Error-free `a + b` pair.
fn two_sum(a: f64, b: f64) -> (f64, f64) {
    let sum = a + b;
    let tail = sum - a;
    let error = (a - (sum - tail)) + (b - tail);
    (sum, error)
}

/// Adds two double-double pairs, retaining the low component through error-free sums.
fn double_double_sum(a_hi: f64, a_lo: f64, b_hi: f64, b_lo: f64) -> (f64, f64) {
    let (sum, error) = two_sum(a_hi, b_hi);
    let low = error + a_lo + b_lo;
    two_sum(sum, low)
}

/// `ln(1+x) - x`, evaluated by its alternating series when `|x|` is small so the quadratic term
/// survives even when it is multiplied by a huge shape.
fn ln1p_minus_x(x: f64) -> f64 {
    if x.abs() >= 0.25 {
        return x.ln_1p() - x;
    }
    let mut power = x * x;
    let mut sum = -0.5 * power;
    for k in 3..=80 {
        power *= x;
        let term = if k % 2 == 0 { -power / k as f64 } else { power / k as f64 };
        let next = sum + term;
        if next == sum {
            break;
        }
        sum = next;
    }
    sum
}

/// Exact difference and the residual the rounded subtraction lost (`value - origin ≈ difference +
/// error`), so a shifted mean can recover terms a large common offset rounds away.
fn two_diff(value: f64, origin: f64) -> (f64, f64) {
    let difference = value - origin;
    let bb = difference - value;
    let error = (value - (difference - bb)) - (origin + bb);
    (difference, error)
}

/// A central observation origin: the column median, falling back to zero when subtracting it
/// would overflow. Unlike the first observation, the median of a symmetric mixed-magnitude axis
/// is zero, so tiny observations are not erased by subtracting a huge endpoint.
fn observation_origin(values: &[f64]) -> f64 {
    let mut sorted: Vec<f64> = values.iter().copied().filter(|value| value.is_finite()).collect();
    if sorted.is_empty() {
        return 0.0;
    }
    sorted.sort_by(|left, right| left.total_cmp(right));
    let middle = sorted.len() / 2;
    let origin = if sorted.len() % 2 == 1 { sorted[middle] } else { sorted[middle - 1] * 0.5 + sorted[middle] * 0.5 };
    if !origin.is_finite() || !values.iter().all(|value| (value - origin).is_finite()) {
        return 0.0;
    }
    // A shift that rounds distinct observations together loses real information: for a mixed
    // huge/small response the median can sit far from the small values. Keep the unshifted path.
    let mut original_distinct: Vec<u64> = sorted.iter().map(|value| value.to_bits()).collect();
    original_distinct.dedup();
    let mut shifted_distinct: Vec<u64> = sorted.iter().map(|value| (value - origin).to_bits()).collect();
    shifted_distinct.sort_unstable();
    shifted_distinct.dedup();
    if original_distinct.len() != shifted_distinct.len() { 0.0 } else { origin }
}

/// Splits a finite nonzero `f64` into a signed mantissa in `[1, 2)` and a binary exponent. Subnormal
/// values are normalized first so callers never multiply or divide them while they remain subnormal.
fn split_power_of_two(value: f64) -> Option<(f64, i32)> {
    if !value.is_finite() || value == 0.0 {
        return None;
    }
    let mut value = value;
    let mut extra = 0;
    if value.abs() < f64::MIN_POSITIVE {
        value *= f64::from_bits(1087u64 << 52);
        extra -= 64;
    }
    let bits = value.to_bits();
    let raw = ((bits >> 52) & 0x7ff) as i32;
    if raw == 0 || raw == 0x7ff {
        return None;
    }
    let mantissa = f64::from_bits((bits & !(0x7ffu64 << 52)) | (1023u64 << 52));
    Some((mantissa, raw - 1023 + extra))
}

/// Multiplies by `2^exponent` in exact power-of-two chunks, rounding at most once for the final
/// subnormal result instead of losing precision in an intermediate overflow or underflow.
fn scale_power_of_two(mut value: f64, mut exponent: i32) -> f64 {
    let up = f64::from_bits(1535u64 << 52);
    let down = f64::from_bits(511u64 << 52);
    while exponent > 512 {
        value *= up;
        exponent -= 512;
        if !value.is_finite() {
            return value;
        }
    }
    while exponent < -512 {
        value *= down;
        exponent += 512;
        if value == 0.0 {
            return value;
        }
    }
    value * f64::from_bits(((1023 + exponent) as u64) << 52)
}

/// Whether two residuals lie strictly on the same side of zero, without multiplying them: a
/// product of two tiny values underflows to zero and reads as "not bracketed".
fn same_sign(left: f64, right: f64) -> bool {
    (left > 0.0 && right > 0.0) || (left < 0.0 && right < 0.0)
}

/// Finds `x` in `[lo, hi]` with `f(x) = target` for a monotone `f`. `hi` is expanded up to
/// `hi_max` while the root is not bracketed. Returns NaN when no root is bracketed.
fn invert(f: impl Fn(f64) -> f64, target: f64, lo: f64, hi: f64, hi_max: f64) -> f64 {
    let (mut lo, mut hi) = (lo, hi);
    let mut f_lo = f(lo) - target;
    let mut f_hi = f(hi) - target;
    let mut expansions = 0;
    // Compare the signs directly: the product of two tiny residuals of the same sign underflows
    // to zero, which would stop the expansion with an interval that does not contain the root.
    while same_sign(f_lo, f_hi) && hi < hi_max && expansions < 1024 {
        lo = hi;
        hi = (hi * 2.0).min(hi_max);
        f_lo = f(lo) - target;
        f_hi = f(hi) - target;
        expansions += 1;
    }
    if f_lo == 0.0 {
        return lo;
    }
    if f_hi == 0.0 {
        return hi;
    }
    if same_sign(f_lo, f_hi) || f_lo.is_nan() || f_hi.is_nan() {
        return f64::NAN;
    }
    let lo_negative = f_lo < 0.0;
    let mut converged = false;
    // Bisection halves the absolute bracket, so reaching a relative 1e-15 near a quantile such as
    // 1e-100 needs ~380 halvings, not 300. The extra iterations only run in that tail: an
    // ordinary quantile stops at the tolerance after a few dozen.
    for _ in 0..1100 {
        let mid = 0.5 * (lo + hi);
        if mid <= lo || mid >= hi {
            // The bracket is at the smallest representable step, so it cannot narrow further.
            converged = true;
            break;
        }
        let f_mid = f(mid) - target;
        if !f_mid.is_finite() {
            // A non-finite residual cannot be classified as above or below the target: report
            // non-convergence instead of collapsing the bracket to a wrong finite value.
            return f64::NAN;
        }
        if f_mid == 0.0 {
            return mid;
        }
        if (f_mid < 0.0) == lo_negative {
            lo = mid;
        } else {
            hi = mid;
        }
        if (hi - lo).abs() <= 1e-15 * mid.abs() {
            converged = true;
            break;
        }
    }
    if !converged {
        // An unconverged bracket is not a quantile: report it instead of returning a midpoint.
        return f64::NAN;
    }
    0.5 * (lo + hi)
}

/// P(T > t) for t ≥ 0. Near zero, `freedom / (freedom + t*t)` rounds to one and loses the
/// complementary tail; use the beta complement on `t*t / (freedom + t*t)` instead.
fn t_upper(t: f64, freedom: f64) -> f64 {
    if !t.is_finite() {
        return 0.0;
    }
    let squared = t * t;
    if squared < freedom * 1.0e-8 {
        return 0.5 * (1.0 - reg_inc_beta(squared / (freedom + squared), 0.5, freedom / 2.0));
    }
    if squared.is_finite() {
        return 0.5 * reg_inc_beta(freedom / (freedom + squared), freedom / 2.0, 0.5);
    }
    // `t*t` overflows while the tail is still representable. A Cauchy tail is exact as
    // `atan(1/t)/π`; otherwise evaluate the same beta argument `x = f/(f+t²) = (f/t)/(t+f/t)`
    // without ever squaring `t`.
    if freedom == 1.0 {
        let inverse = 1.0 / t;
        return if inverse.is_finite() { inverse.atan() / PI } else { 0.0 };
    }
    let ratio = freedom / t;
    if !ratio.is_finite() || ratio <= 0.0 {
        return 0.0;
    }
    let x = ratio / (t + ratio);
    if x > 0.0 {
        0.5 * reg_inc_beta(x, freedom / 2.0, 0.5)
    } else {
        // `x` underflowed to zero while the tail is still representable: the small-x limit of
        // the beta function uses `ln x` directly (`beta_cf(..., 0) = 1`).
        let log_x = ratio.ln() - (t + ratio).ln();
        let a = freedom / 2.0;
        let front = (-ln_beta(a, 0.5) + a * log_x).exp();
        0.5 * front / a
    }
}

fn t_cdf(t: f64, freedom: f64) -> f64 {
    if t >= 0.0 { 1.0 - t_upper(t, freedom) } else { t_upper(-t, freedom) }
}

/// `ln(1 + t^2 / freedom)` without forming an overflowing square when `t` is huge.
fn ln_one_plus_square_ratio(t: f64, freedom: f64) -> f64 {
    let squared = t * t;
    if squared.is_finite() { (squared / freedom).ln_1p() } else { 2.0 * t.abs().ln() - freedom.ln() }
}

fn t_pdf(t: f64, freedom: f64) -> f64 {
    let log_ratio = ln_one_plus_square_ratio(t, freedom);
    (ln_gamma_half_ratio(freedom / 2.0) - 0.5 * (freedom.ln() + PI.ln()) - (freedom + 1.0) / 2.0 * log_ratio).exp()
}

/// `ln Γ(x + 1/2) - ln Γ(x)`, using the Stirling expansion for large `x` where subtracting two
/// huge log-gamma values would lose the small difference.
fn ln_gamma_half_ratio(x: f64) -> f64 {
    if x >= 1.0e4 {
        let inverse = 1.0 / x;
        let squared = inverse * inverse;
        let fourth = squared * squared;
        0.5 * x.ln() - inverse / 8.0 + inverse * squared / 192.0 - inverse * fourth / 640.0 + 17.0 * inverse * fourth * squared / 14336.0
    } else {
        ln_gamma(x + 0.5) - ln_gamma(x)
    }
}

/// Natural logarithm of `P(T > t)` for `t > 0`. When the tail itself underflows to zero, the
/// small-x beta asymptotic keeps the log-tail finite so subnormal targets still invert.
fn t_upper_log(t: f64, freedom: f64) -> f64 {
    if t <= 0.0 {
        return 0.5_f64.ln();
    }
    if freedom == 1.0 {
        let inverse = 1.0 / t;
        let tail = if inverse.is_finite() { inverse.atan() / PI } else { 0.0 };
        return if tail > 0.0 { tail.ln() } else { -(PI * t).ln() };
    }
    let tail = t_upper(t, freedom);
    if tail >= f64::MIN_POSITIVE {
        return tail.ln();
    }
    // A subnormal (or underflowed) tail has too few representable steps for `ln(tail)` to be
    // accurate. Compute the series-branch log directly:
    // `0.5 * I_x(a, 1/2) = 0.5 * exp(-ln B(a, 1/2) + a ln x + b ln(1-x)) * beta_cf(a, b, x) / a`
    // with `x = f / (f + t^2)`, `a = f/2` and `b = 1/2`.
    let a = freedom / 2.0;
    let b = 0.5;
    let log_x = -ln_one_plus_square_ratio(t, freedom);
    let squared = t * t;
    let x = if squared.is_finite() {
        freedom / (freedom + squared)
    } else {
        let ratio = freedom / t;
        ratio / (t + ratio)
    };
    let correction = if x > 0.0 { beta_cf(a, b, x).ln() } else { 0.0 };
    0.5_f64.ln() - ln_beta(a, b) + a * log_x + b * (-x).ln_1p() - a.ln() + correction
}

/// Solves `P(T > t) = exp(log_q)` in log-tail space, for tails too small to represent directly.
fn t_inv_upper_log_tail(log_q: f64, freedom: f64) -> f64 {
    invert(|t| t_upper_log(t, freedom), log_q, 0.0, 1.0, 1e300)
}

/// The non-negative t with P(T > t) = q, for q in (0, 0.5].
fn t_inv_upper(q: f64, freedom: f64) -> f64 {
    if q >= 0.5 {
        return 0.0;
    }
    if q <= 0.0 {
        return f64::NAN;
    }
    // A Cauchy (one degree of freedom) has the closed-form quantile tan(pi*(1/2 - q)).
    // For small q, `0.5 - q` loses the tail digits; use the reciprocal tangent cot(pi*q) instead.
    // Near q = 0.5 the complementary angle is exact under Sterbenz's lemma and keeps tan small.
    if freedom == 1.0 {
        return if q < 0.25 { 1.0 / (PI * q).tan() } else { (PI * (0.5 - q)).tan().abs() };
    }
    invert(|t| t_upper(t, freedom), q, 0.0, 1.0, 1e300)
}
