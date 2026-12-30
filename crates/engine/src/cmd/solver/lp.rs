use super::model::Goal;
use super::problem::Evaluator;
use super::{CellRef, EPS, LP_WORK};

/// Per-row feasibility tolerance, relative to the row's own size (see [`violates_rows`]), between
/// pivot `EPS` (`1e-9`) and `PRECISION` (`1e-6`).
const FEAS_TOL: f64 = 1e-7;

/// Extra allowance relative to the row's terms `Σ|a_j y_j|`: only floating-point error of the dot
/// product and the pivots (a few units in the last place), so large variables forced by other rows
/// cannot hide a violation. At 1e-12, terms of 1e12 already hid a miss of 1. The same share of an
/// offset is the rounding allowed for moving a bound into it (see [`linked_offsets`]).
const TERM_TOL: f64 = 16.0 * f64::EPSILON;

/// A tableau coefficient at or below this is elimination noise, not a way to close a row.
const ROW_NOISE: f64 = 1e-12;

// ---------------------------------------------------------------- evaluation

type BoundRow = (Vec<(usize, f64)>, Sense, f64);

/// A row of an LP: coefficients, sense and right side.
pub(super) type LpRow = (Vec<f64>, Sense, f64);

/// Objective (gradient, constant), per-row (gradient, constant), and the size of the cell values at
/// the start point: per row, then the objective's (the last entry).
pub(super) type Linearized = ((Vec<f64>, f64), Vec<(Vec<f64>, f64)>, Vec<f64>);

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Sense {
    Le,
    Ge,
    Eq,
}

/// A scalar constraint `lhs (sense) rhs`.
#[derive(Clone, Debug)]
pub(super) struct Row {
    pub(super) lhs: CellRef,
    pub(super) sense: Sense,
    pub(super) rhs: Option<CellRef>,
    pub(super) rhs_const: f64,
}

/// What a relaxation (or the whole solve) ended with.
#[derive(Clone, Debug)]
pub(super) enum Outcome {
    /// x, objective to minimise, and whether the solver converged (vs. ran out of budget).
    Solved(Vec<f64>, f64, bool),
    Infeasible,
    Unbounded,
    Limit,
}

/// A column of the simplex tableau standing for a variable: `x_var = offset + Σ sign·y`.
pub(super) struct Map {
    pub(super) var: usize,
    pub(super) sign: f64,
}

struct VariableMap {
    columns: Vec<Map>,
    offset: Vec<f64>,
    bound_rows: Vec<BoundRow>,
}

/// The final tableau of an optimal LP, for the Sensitivity report.
pub(super) struct FinalTableau {
    /// Rows `B⁻¹A | B⁻¹b`.
    pub(super) t: Vec<Vec<f64>>,
    pub(super) basis: Vec<usize>,
    /// The phase-2 reduced costs.
    pub(super) obj: Vec<f64>,
    pub(super) width: usize,
    /// The first artificial column.
    pub(super) first_art: usize,
    pub(super) cols: Vec<Map>,
    /// Per input row: the column that started as its unit column, and whether the row was
    /// negated to make its right side non-negative.
    pub(super) ident: Vec<usize>,
    pub(super) flipped: Vec<bool>,
}

struct Tableau {
    rows: Vec<Vec<f64>>,
    basis: Vec<usize>,
    width: usize,
    decision_cols: usize,
    slack_cols: usize,
    artificial_cols: usize,
}

fn map_variables(n: usize, lo: &[f64], hi: &[f64]) -> VariableMap {
    let mut columns = Vec::new();
    let mut offset = vec![0.0; n];
    let mut bound_rows = Vec::new();
    for j in 0..n {
        let lower = lo.get(j).copied().unwrap_or(f64::NEG_INFINITY);
        let upper = hi.get(j).copied().unwrap_or(f64::INFINITY);
        if lower.is_finite() {
            if let Some(value) = offset.get_mut(j) {
                *value = lower;
            }
            columns.push(Map { var: j, sign: 1.0 });
            if upper.is_finite() {
                bound_rows.push((vec![(columns.len() - 1, 1.0)], Sense::Le, upper - lower));
            }
        } else if upper.is_finite() {
            if let Some(value) = offset.get_mut(j) {
                *value = upper;
            }
            columns.push(Map { var: j, sign: -1.0 });
        } else {
            columns.push(Map { var: j, sign: 1.0 });
            columns.push(Map { var: j, sign: -1.0 });
        }
    }
    VariableMap { columns, offset, bound_rows }
}

/// The rows over the tableau's columns, each with a non-negative right side, and per row
/// whether it was negated to get there.
fn normalize_rows(rows: &[(Vec<f64>, Sense, f64)], bound_rows: Vec<BoundRow>, columns: &[Map], offset: &[f64]) -> (Vec<LpRow>, Vec<bool>) {
    let width = columns.len();
    let mut transformed = Vec::with_capacity(rows.len() + bound_rows.len());
    for (coefficients, sense, rhs) in rows {
        let mut row = vec![0.0; width];
        for (index, mapping) in columns.iter().enumerate() {
            if let Some(value) = row.get_mut(index) {
                *value = coefficients.get(mapping.var).copied().unwrap_or(0.0) * mapping.sign;
            }
        }
        let shift: f64 = coefficients.iter().zip(offset).map(|(coefficient, base)| coefficient * base).sum();
        transformed.push((row, *sense, rhs - shift));
    }
    for (entries, sense, rhs) in bound_rows {
        let mut row = vec![0.0; width];
        for (index, value) in entries {
            if let Some(slot) = row.get_mut(index) {
                *slot = value;
            }
        }
        transformed.push((row, sense, rhs));
    }
    // Rows with a negative right side are negated so every right side is >= 0.
    let flipped = transformed.iter().map(|row| row.2 < 0.0).collect();
    let normalized = transformed
        .into_iter()
        .map(|(row, sense, rhs)| {
            if rhs < 0.0 {
                let sense = match sense {
                    Sense::Le => Sense::Ge,
                    Sense::Ge => Sense::Le,
                    Sense::Eq => Sense::Eq,
                };
                (row.iter().map(|v| -v).collect(), sense, -rhs)
            } else {
                (row, sense, rhs)
            }
        })
        .collect();
    (normalized, flipped)
}

fn build_tableau(normalized: &[(Vec<f64>, Sense, f64)], decision_cols: usize, slack_cols: usize, artificial_cols: usize) -> Tableau {
    let width = decision_cols + slack_cols + artificial_cols;
    let mut rows = Vec::with_capacity(normalized.len());
    let mut basis = vec![0usize; normalized.len()];
    let (mut slack, mut artificial) = (decision_cols, decision_cols + slack_cols);
    for (i, (coefficients, sense, rhs)) in normalized.iter().enumerate() {
        let mut row = vec![0.0; width + 1];
        for (value, coefficient) in row.iter_mut().zip(coefficients) {
            *value = *coefficient;
        }
        let basic = match sense {
            Sense::Le => {
                if let Some(value) = row.get_mut(slack) {
                    *value = 1.0;
                }
                let basic = slack;
                slack += 1;
                basic
            }
            Sense::Ge => {
                if let Some(value) = row.get_mut(slack) {
                    *value = -1.0;
                }
                slack += 1;
                if let Some(value) = row.get_mut(artificial) {
                    *value = 1.0;
                }
                let basic = artificial;
                artificial += 1;
                basic
            }
            Sense::Eq => {
                if let Some(value) = row.get_mut(artificial) {
                    *value = 1.0;
                }
                let basic = artificial;
                artificial += 1;
                basic
            }
        };
        if let Some(value) = row.get_mut(width) {
            *value = *rhs;
        }
        if let Some(slot) = basis.get_mut(i) {
            *slot = basic;
        }
        rows.push(row);
    }
    Tableau { rows, basis, width, decision_cols, slack_cols, artificial_cols }
}

/// Whether the point breaks a row. Each row may miss by `FEAS_TOL` of its own size plus
/// `TERM_TOL * Σ|a_j v_j|`. A row's size is the largest of its right side, its largest coefficient
/// (the change one unit of a variable makes) and the size of the cell values it was differenced
/// from, `cell_size` (at most 1; a row without one has none). The size is the row's own, so an
/// unrelated large row cannot hide a violation, and a miss that is a unit of a variable counts
/// however small the coefficients are: `1e-7·x ≥ 1.5e-7` cannot be missed by `5e-8`.
///
/// `rebuilt` is, per variable, the size of the numbers its value was worked out from: a point
/// near zero that is the difference of two values of `1e10` carries their rounding, not its own.
/// Each row may also miss by `TERM_TOL * Σ|a_j rebuilt_j|`; it is empty for a point taken as given.
pub(super) fn violates_rows(rows: &[LpRow], cell_size: &[f64], point: &[f64], rebuilt: &[f64]) -> bool {
    rows.iter().enumerate().any(|(k, (coeffs, sense, rhs))| {
        let lhs: f64 = coeffs.iter().zip(point).map(|(a, v)| a * v).sum();
        let terms: f64 = coeffs.iter().zip(point).map(|(a, v)| (a * v).abs()).sum();
        let substituted: f64 = coeffs.iter().zip(rebuilt).map(|(a, m)| (a * m).abs()).sum();
        let viol = match sense {
            Sense::Le => lhs - rhs,
            Sense::Ge => rhs - lhs,
            Sense::Eq => (lhs - rhs).abs(),
        };
        let cell = cell_size.get(k).copied().filter(|s| s.is_finite()).map_or(0.0, |s| s.min(1.0));
        let size = coeffs.iter().fold(rhs.abs().max(cell), |size, a| size.max(a.abs()));
        viol > FEAS_TOL * size + TERM_TOL * (terms + substituted)
    })
}

/// What a point over the tableau's decision columns `y` must satisfy, shared by Phase I, its
/// cleanup and the final point. The rows are checked as given, over the variables themselves
/// (`x = offset + Σ sign·y`), so a bound moved into the offset does not change a row's size. It
/// widens the allowances only by the rounding the substitution leaves (`TERM_TOL` of
/// [`linked_offsets`]). The variables' bounds are checked on their own, over the columns.
struct Feasible<'a> {
    rows: &'a [LpRow],
    cell_size: &'a [f64],
    cols: &'a [Map],
    offset: &'a [f64],
    /// Per variable, [`linked_offsets`].
    carried: Vec<f64>,
    /// The columns with an upper bound (over `y ≥ 0`) and that bound.
    caps: Vec<(usize, f64)>,
}

impl Feasible<'_> {
    /// Whether a column is negative or over its bound.
    fn breaks_bounds(&self, y: &[f64]) -> bool {
        self.cols.iter().zip(y).any(|(map, &v)| v < -(FEAS_TOL + self.rounding(map.var)))
            || self.caps.iter().any(|&(c, cap)| {
                let v = y.get(c).copied().unwrap_or(0.0);
                let rounding = self.cols.get(c).map_or(0.0, |map| self.rounding(map.var));
                v - cap > FEAS_TOL * 1.0_f64.max(cap.abs()) + TERM_TOL * v.abs() + rounding
            })
    }

    /// The rounding the offsets leave in a column of variable `var`.
    fn rounding(&self, var: usize) -> f64 {
        TERM_TOL * self.carried.get(var).copied().unwrap_or(0.0)
    }

    /// The variables at the point `y`.
    fn variables(&self, y: &[f64]) -> Vec<f64> {
        let mut x = self.offset.to_vec();
        for (map, v) in self.cols.iter().zip(y) {
            if let Some(slot) = x.get_mut(map.var) {
                *slot += map.sign * v;
            }
        }
        x
    }

    fn violates(&self, y: &[f64]) -> bool {
        if self.breaks_bounds(y) {
            return true;
        }
        let mut rebuilt = self.carried.clone();
        for (map, v) in self.cols.iter().zip(y) {
            if let Some(slot) = rebuilt.get_mut(map.var) {
                *slot += v.abs();
            }
        }
        violates_rows(self.rows, self.cell_size, &self.variables(y), &rebuilt)
    }
}

/// Per variable, the largest offset among it and the variables that rows link it to. A bound moved
/// into an offset leaves rounding of that size in the right sides (`rhs − Σ a·offset`), and pivots
/// carry it to every linked column, also to one whose own offset is zero. Variables no row links
/// to a large offset keep their tight allowance.
fn linked_offsets(rows: &[LpRow], offset: &[f64]) -> Vec<f64> {
    let mut size: Vec<f64> = offset.iter().map(|o| o.abs()).collect();
    loop {
        let mut grew = false;
        // Both ways round, so a chain of rows in either order is followed in one pass.
        for (coeffs, _, _) in rows.iter().chain(rows.iter().rev()) {
            let most = coeffs.iter().zip(&size).filter(|(a, _)| **a != 0.0).fold(0.0, |most: f64, (_, s)| most.max(*s));
            for (a, s) in coeffs.iter().zip(&mut size) {
                if *a != 0.0 && *s < most {
                    *s = most;
                    grew = true;
                }
            }
        }
        if !grew {
            return size;
        }
    }
}

/// Takes `cost` from the work budget, or ends the solve at its limit.
fn spend(budget: &mut u64, cost: u64) -> Result<(), Outcome> {
    *budget = budget.checked_sub(cost).ok_or(Outcome::Limit)?;
    Ok(())
}

fn phase_one(tableau: &mut Tableau, check: &Feasible, unit: &[usize], fine: Fine, budget: &mut u64) -> Result<(), Outcome> {
    if tableau.artificial_cols == 0 {
        return Ok(());
    }
    let mut objective = vec![0.0; tableau.width + 1];
    for column in tableau.decision_cols + tableau.slack_cols..tableau.width {
        if let Some(value) = objective.get_mut(column) {
            *value = 1.0;
        }
    }
    for (i, row) in tableau.rows.iter().enumerate() {
        if tableau.basis.get(i).is_some_and(|basic| *basic >= tableau.decision_cols + tableau.slack_cols) {
            for (value, coefficient) in objective.iter_mut().zip(row) {
                *value -= coefficient;
            }
        }
    }
    let all = vec![true; tableau.width];
    if matches!(simplex(&mut tableau.rows, &mut tableau.basis, &mut objective, &all, Pass::PhaseOne, budget), Step::Limit) {
        return Err(Outcome::Limit);
    }
    // A point that breaks a row may only lack a pivot below `EPS`: the improvement is `1e-10` where
    // a variable is large. Pivot on those that are more than rounding (a ratio test keeps every
    // value non-negative), then judge the point.
    if check.violates(&basic_point(tableau)) {
        if matches!(simplex(&mut tableau.rows, &mut tableau.basis, &mut objective, &all, Pass::Retry(fine), budget), Step::Limit) {
            return Err(Outcome::Limit);
        }
        if check.violates(&basic_point(tableau)) {
            return Err(Outcome::Infeasible);
        }
    }
    let open = tableau.decision_cols + tableau.slack_cols;
    let rows = tableau.rows.len() as u64;
    // Per input row, the size of what the offsets took from its right side.
    let shifted: Vec<f64> = check.rows.iter().map(|(coeffs, _, _)| coeffs.iter().zip(&check.carried).map(|(a, c)| (a * c).abs()).sum()).collect();
    // The rounding that leaves in a tableau row's right side. The row is `Σ_k m_k · input_k`, with
    // `m_k` its entry in input row `k`'s unit column.
    let rounding = |row: &[f64]| TERM_TOL * unit.iter().zip(&shifted).map(|(&u, s)| row.get(u).copied().unwrap_or(0.0).abs() * s).sum::<f64>();
    for i in 0..tableau.rows.len() {
        if tableau.basis.get(i).is_none_or(|basic| *basic < open) {
            continue;
        }
        let Some(row) = tableau.rows.get(i) else { continue };
        let residual = row.get(tableau.width).copied().unwrap_or(0.0);
        // A residual this small is zero: `EPS`, or the offsets' rounding.
        let zero = EPS + rounding(row);
        // The columns that take the artificial out without making a value negative: either sign at
        // a zero residual, otherwise the residual's sign. A coefficient at or below `EPS` counts
        // too when it is more than rounding, or Phase II could grow the artificial left basic.
        let mut closers: Vec<(usize, f64)> = Vec::new();
        for (c, &v) in row.iter().take(open).enumerate() {
            if residual.abs() > zero && (v > 0.0) != (residual > 0.0) {
                continue;
            }
            if v.abs() > EPS {
                closers.push((c, v.abs()));
            } else if v.abs() > ROW_NOISE {
                // Telling it from rounding sums over the rows.
                spend(budget, rows + 1)?;
                if fine(row, c) {
                    closers.push((c, v.abs()));
                }
            }
        }
        // Largest first: that keeps a leftover artificial value from being amplified into a
        // far-off point, as a pivot on a tiny coefficient would.
        closers.sort_by(|a, b| b.1.total_cmp(&a.1));
        let mut largest: Option<(usize, f64)> = None;
        for (column, value) in row.iter().take(open).enumerate() {
            if value.abs() > EPS && largest.is_none_or(|(_, b)| value.abs() > b) {
                largest = Some((column, value.abs()));
            }
        }
        // Failing those, the largest coefficient of either sign, which keeps the miss as a
        // negative value within the row's tolerance.
        let fallback = largest.map(|(column, _)| column).filter(|column| closers.iter().all(|(c, _)| c != column));
        let mut pivoted = false;
        for column in closers.iter().map(|&(c, _)| c).chain(fallback) {
            if try_pivot(tableau, &mut objective, check, i, column, budget)? {
                pivoted = true;
                break;
            }
        }
        if pivoted {
            continue;
        }
        // The row still reads `a + Σ c_j v_j = r`. With r above zero, unless some column has a positive
        // coefficient, no point with v ≥ 0 brings the artificial to zero, so the rows contradict
        // each other. A row with no coefficient above `EPS` is left to the final point check.
        if largest.is_some() && residual > zero && tableau.rows.get(i).is_some_and(|row| !row.iter().take(open).any(|&c| c > ROW_NOISE)) {
            return Err(Outcome::Infeasible);
        }
    }
    // A basic value below zero by rounding alone is zero: Phase II would pick its row to leave
    // first and divide it by the pivot, moving the point by many times the rounding.
    for row in &mut tableau.rows {
        let zero = rounding(row);
        if let Some(value) = row.get_mut(tableau.width)
            && *value < 0.0
            && *value >= -zero
        {
            *value = 0.0;
        }
    }
    Ok(())
}

/// Pivots row `r` on column `j` when the new point satisfies the rows, so the model is not judged
/// by a point the cleanup itself made infeasible. The point is worked out from column `j` and the
/// right side first and the tableau is only updated for a pivot that is kept (no copy to undo).
/// The work is taken from the budget, a candidate that breaks a bound or a sign is dropped before
/// the rows are summed, and one that breaks a row before the tableau is touched.
fn try_pivot(tableau: &mut Tableau, objective: &mut [f64], check: &Feasible, r: usize, j: usize, budget: &mut u64) -> Result<bool, Outcome> {
    let rows = tableau.rows.len() as u64;
    let columns = tableau.decision_cols as u64 + 1;
    spend(budget, rows + columns)?;
    if tableau.rows.get(r).and_then(|row| row.get(j)).is_none_or(|&entry| entry == 0.0) {
        return Ok(false);
    }
    let point = pivoted_point(tableau, r, j);
    if check.breaks_bounds(&point) {
        return Ok(false);
    }
    spend(budget, (check.rows.len() as u64 + 1).saturating_mul(columns))?;
    if check.violates(&point) {
        return Ok(false);
    }
    spend(budget, (rows + 1).saturating_mul(tableau.width as u64 + 1))?;
    pivot(&mut tableau.rows, objective, r, j);
    if let Some(basic) = tableau.basis.get_mut(r) {
        *basic = j;
    }
    Ok(true)
}

/// The values of the decision columns after pivoting row `r` on column `j`, from the current
/// column `j` and right side alone: no tableau is copied.
fn pivoted_point(tableau: &Tableau, r: usize, j: usize) -> Vec<f64> {
    let mut y = basic_point(tableau);
    let entry = |i: usize, c: usize| tableau.rows.get(i).and_then(|row| row.get(c)).copied().unwrap_or(0.0);
    let step = entry(r, tableau.width) / entry(r, j);
    if let Some(slot) = tableau.basis.get(r).and_then(|&basic| y.get_mut(basic)) {
        *slot = 0.0;
    }
    for (i, &basic) in tableau.basis.iter().enumerate() {
        if i != r
            && let Some(slot) = y.get_mut(basic)
        {
            *slot = entry(i, tableau.width) - entry(i, j) * step;
        }
    }
    if let Some(slot) = y.get_mut(j) {
        *slot = step;
    }
    y
}

/// Whether entry `j` of a tableau row is no more than the rounding left where input rows cancel,
/// or in the linearisation that made them. The row is `Σ_k m_k · input_k`, with `m_k` its entry in
/// input row `k`'s unit column. An input coefficient is a difference of two cell values, so it
/// carries an error of a few units in the last place of that row's value, `scale_k`, however small
/// the coefficient is; that error is added to the terms before `TERM_TOL` is applied.
fn is_rounding(row: &[f64], input: &[LpRow], unit: &[usize], scale: &[f64], j: usize) -> bool {
    let Some(value) = row.get(j) else { return true };
    // The normalized rows already hold all decision columns. Every other column starts as a
    // signed unit vector, so its one contributing term has magnitude |value|. No tableau copy.
    let mut terms = if input.first().is_some_and(|r| j < r.0.len()) { 0.0 } else { value.abs() };
    for ((&u, (from, _, _)), s) in unit.iter().zip(input).zip(scale) {
        let m = row.get(u).copied().unwrap_or(0.0).abs();
        terms += m * from.get(j).copied().unwrap_or(0.0).abs() + m * s;
    }
    value.abs() <= TERM_TOL * terms
}

/// The values of the decision columns at the tableau's current basis.
fn basic_point(tableau: &Tableau) -> Vec<f64> {
    let mut y = vec![0.0; tableau.decision_cols];
    for (i, row) in tableau.rows.iter().enumerate() {
        if let Some(&basic) = tableau.basis.get(i)
            && basic < tableau.decision_cols
            && let Some(slot) = y.get_mut(basic)
        {
            *slot = row.get(tableau.width).copied().unwrap_or(0.0);
        }
    }
    y
}

/// Depth-first branch and bound over a relaxation solver; returns the best integer point.
/// `fixed` is the part of every relaxation's value that no branch can change (the objective's
/// constant and the terms of variables fixed at the root). The numerical pruning tolerance is
/// measured from whichever of the value and its non-fixed part is smaller, so a large term that
/// cancels out of the objective — a constant, or a coefficient whose variable every relaxation
/// happens to set the same way — cannot prune a better integer point.
pub(super) fn branch_and_bound(
    lo: &[f64],
    hi: &[f64],
    integer: &[bool],
    max_nodes: usize,
    gap: f64,
    fixed: f64,
    relax: &mut dyn FnMut(&[f64], &[f64]) -> Outcome,
) -> (Outcome, usize) {
    let mut stack: Vec<(Vec<f64>, Vec<f64>)> = vec![(lo.to_vec(), hi.to_vec())];
    let mut best: Option<(Vec<f64>, f64)> = None;
    let mut nodes = 0usize;
    let mut limited = false;
    let mut root = true;
    while let Some((l, h)) = stack.pop() {
        if nodes >= max_nodes {
            limited = true;
            break;
        }
        nodes += 1;
        let out = relax(&l, &h);
        let was_root = std::mem::replace(&mut root, false);
        let (x, obj, converged) = match out {
            Outcome::Solved(x, obj, c) => (x, obj, c),
            Outcome::Unbounded if was_root => return (Outcome::Unbounded, nodes),
            Outcome::Limit => {
                limited = true;
                break;
            }
            _ => continue,
        };
        if !converged {
            limited = true;
        }
        if let Some((_, b)) = &best
            && obj >= b - gap * b.abs().max(1e-12) - 1e-9 * (1.0 + b.abs().min((b - fixed).abs()))
        {
            continue;
        }
        // The most fractional integer variable.
        let frac = x
            .iter()
            .zip(integer)
            .enumerate()
            .filter(|(_, (_, int))| **int)
            .map(|(j, (v, _))| (j, (v - v.round()).abs()))
            .filter(|(_, f)| *f > 1e-6)
            .max_by(|a, b| a.1.total_cmp(&b.1));
        match frac {
            None => {
                let snapped: Vec<f64> = x.iter().zip(integer).map(|(v, int)| if *int { v.round() } else { *v }).collect();
                best = Some((snapped, obj));
            }
            Some((j, _)) => {
                let v = x.get(j).copied().unwrap_or(0.0);
                let (mut down_h, mut up_l) = (h.clone(), l.clone());
                if let Some(e) = down_h.get_mut(j) {
                    *e = e.min(v.floor());
                }
                if let Some(e) = up_l.get_mut(j) {
                    *e = e.max(v.ceil());
                }
                // Explore the nearer side first (pushed last).
                if v - v.floor() < 0.5 {
                    stack.push((up_l, h));
                    stack.push((l, down_h));
                } else {
                    stack.push((l, down_h));
                    stack.push((up_l, h));
                }
            }
        }
    }
    match best {
        Some((x, obj)) => (Outcome::Solved(x, obj, !limited), nodes),
        None if limited => (Outcome::Limit, nodes),
        None => (Outcome::Infeasible, nodes),
    }
}

// ---------------------------------------------------------------- simplex

/// Pivots the tableau on (r, j), updating the objective row.
fn pivot(t: &mut [Vec<f64>], obj: &mut [f64], r: usize, j: usize) {
    let Some(prow) = t.get_mut(r) else { return };
    let pv = prow.get(j).copied().unwrap_or(0.0);
    if pv == 0.0 {
        return;
    }
    for v in prow.iter_mut() {
        *v /= pv;
    }
    let prow = prow.clone();
    for (i, row) in t.iter_mut().enumerate() {
        if i == r {
            continue;
        }
        let f = row.get(j).copied().unwrap_or(0.0);
        if f != 0.0 {
            for (v, p) in row.iter_mut().zip(&prow) {
                *v -= f * p;
            }
        }
    }
    let f = obj.get(j).copied().unwrap_or(0.0);
    if f != 0.0 {
        for (v, p) in obj.iter_mut().zip(&prow) {
            *v -= f * p;
        }
    }
}

enum Step {
    Optimal,
    Unbounded,
    Limit,
}

/// Whether a tableau entry of `ROW_NOISE` to `EPS` is more than rounding, given its row and column.
type Fine<'a> = &'a dyn Fn(&[f64], usize) -> bool;

enum Pass<'a> {
    PhaseOne,
    Retry(Fine<'a>),
    PhaseTwo(Fine<'a>),
}

/// A tiny pivot can magnify a negative entry enough to erase its cost when it enters next.
/// Prefer an improving column that relaxes this row. If the reverse step is below the noise
/// floor and there is no such column, the tableau cannot certify a result at this precision.
fn phase_two_pivot(row: &[f64], j: usize, obj: &[f64], allowed: &[bool], skipped: &mut [bool], bland: bool) -> Result<bool, Step> {
    let Some(&pivot) = row.get(j).filter(|&&v| v <= EPS) else { return Ok(true) };
    let mut unstable = false;
    for (k, (&a, &d)) in row.iter().zip(obj).enumerate() {
        if a >= -EPS || !allowed.get(k).copied().unwrap_or(false) {
            continue;
        }
        if !bland && d < -EPS && skipped.get(k) == Some(&false) {
            if let Some(slot) = skipped.get_mut(j) {
                *slot = true;
            }
            return Ok(false);
        }
        unstable |= -a * ROW_NOISE >= pivot;
    }
    if unstable { Err(Step::Limit) } else { Ok(true) }
}

/// Both the Phase I retry and Phase II must respect small pivots in the ratio test. Only the
/// retry also admits smaller reduced costs and skips columns without a leaving row.
fn simplex(t: &mut [Vec<f64>], basis: &mut [usize], obj: &mut [f64], allowed: &[bool], pass: Pass, budget: &mut u64) -> Step {
    let n = obj.len().saturating_sub(1);
    let cost = (t.len() as u64 + 1).saturating_mul(n as u64 + 1).max(1);
    let (floor, fine) = match pass {
        Pass::PhaseOne => (EPS, None),
        Pass::Retry(f) => (ROW_NOISE, Some(f)),
        Pass::PhaseTwo(f) => (EPS, Some(f)),
    };
    let mut skipped = vec![false; n];
    let mut stalled = 0u32;
    loop {
        if *budget < cost {
            return Step::Limit;
        }
        *budget -= cost;
        let bland = stalled > 50;
        let mut enter = None;
        let mut best = -floor;
        for (j, d) in obj.iter().take(n).enumerate() {
            if !allowed.get(j).copied().unwrap_or(false) || skipped.get(j).copied().unwrap_or(false) || *d >= -floor {
                continue;
            }
            if bland {
                enter = Some(j);
                break;
            }
            if *d < best {
                best = *d;
                enter = Some(j);
            }
        }
        let Some(j) = enter else { return Step::Optimal };
        let mut leave: Option<(usize, f64)> = None;
        for (i, row) in t.iter().enumerate() {
            let a = row.get(j).copied().unwrap_or(0.0);
            if a <= EPS && !(a > ROW_NOISE && fine.is_some_and(|f| f(row, j))) {
                continue;
            }
            let ratio = row.get(n).copied().unwrap_or(0.0) / a;
            let better = match leave {
                None => true,
                Some((li, lr)) => ratio < lr - 1e-12 || (ratio <= lr + 1e-12 && basis.get(i) < basis.get(li)),
            };
            if better {
                leave = Some((i, ratio));
            }
        }
        let Some((r, ratio)) = leave else {
            if matches!(pass, Pass::Retry(_)) {
                if let Some(slot) = skipped.get_mut(j) {
                    *slot = true;
                }
                continue;
            }
            return Step::Unbounded;
        };
        if matches!(pass, Pass::PhaseTwo(_)) {
            // A deferred column is eligible again as soon as the basis changes. Never defer
            // the last improving column, or change Bland's order when breaking a cycle.
            if let Some(row) = t.get(r) {
                match phase_two_pivot(row, j, obj, allowed, &mut skipped, bland) {
                    Ok(true) => {}
                    Ok(false) => continue,
                    Err(step) => return step,
                }
            }
            skipped.fill(false);
        }
        stalled = if ratio <= EPS { stalled + 1 } else { 0 };
        pivot(t, obj, r, j);
        if let Some(b) = basis.get_mut(r) {
            *b = j;
        }
    }
}

/// Minimises `c·x` subject to `rows` (coefficients, sense, rhs) and `lo ≤ x ≤ hi`. `cell_size` is
/// per row the size of the cell value its coefficients were differenced from (see
/// [`SimplexProgram`]); a row without one is taken to be as large as its right side.
pub(super) fn solve_lp(c: &[f64], rows: &[(Vec<f64>, Sense, f64)], cell_size: &[f64], lo: &[f64], hi: &[f64], budget: &mut u64) -> Outcome {
    solve_lp_tableau(c, rows, cell_size, lo, hi, budget).0
}

/// [`solve_lp`], with the final tableau when it is optimal.
pub(super) fn solve_lp_tableau(
    c: &[f64],
    rows: &[(Vec<f64>, Sense, f64)],
    cell_size: &[f64],
    lo: &[f64],
    hi: &[f64],
    budget: &mut u64,
) -> (Outcome, Option<FinalTableau>) {
    if lo.iter().zip(hi).any(|(l, h)| l > h) {
        return (Outcome::Infeasible, None);
    }
    // x_j = offset + Σ sign·y_k with y ≥ 0.
    let mapping = map_variables(c.len(), lo, hi);
    let VariableMap { columns: cols, offset, bound_rows: extra } = mapping;
    let ny = cols.len();
    // Rows over y: (coefficients, sense, rhs).
    let caps: Vec<(usize, f64)> = extra.iter().filter_map(|(entries, _, rhs)| entries.first().map(|&(column, _)| (column, *rhs))).collect();
    let (normalized, flipped) = normalize_rows(rows, extra, &cols, &offset);
    let n_slack = normalized.iter().filter(|row| row.1 != Sense::Eq).count();
    let n_art = normalized.iter().filter(|row| row.1 != Sense::Le).count();
    let mut tableau = build_tableau(&normalized, ny, n_slack, n_art);
    // Each row's starting basic column is its unit column.
    let ident = tableau.basis.clone();
    // The input rows come first in `normalized`, then the bound rows, which have no linearisation.
    let scale: Vec<f64> = normalized
        .iter()
        .enumerate()
        .map(|(k, row)| {
            row.2.abs().max(rows.get(k).map_or(0.0, |r| r.2.abs())).max(cell_size.get(k).copied().filter(|s| s.is_finite()).unwrap_or(0.0))
        })
        .collect();
    let check = Feasible { rows, cell_size, cols: &cols, offset: &offset, carried: linked_offsets(rows, &offset), caps };
    let fine = |row: &[f64], j: usize| !is_rounding(row, &normalized, &ident, &scale, j);
    if let Err(outcome) = phase_one(&mut tableau, &check, &ident, &fine, budget) {
        return (outcome, None);
    }
    let Tableau { rows: mut t, mut basis, width, decision_cols: ny, slack_cols: n_slack, .. } = tableau;
    let is_art = |column: usize| column >= ny + n_slack && column < width;
    // Phase 2: the real costs; artificials may not re-enter.
    let mut cost = vec![0.0; width + 1];
    for (k, mp) in cols.iter().enumerate() {
        if let Some(v) = cost.get_mut(k) {
            *v = c.get(mp.var).copied().unwrap_or(0.0) * mp.sign;
        }
    }
    let mut obj = cost.clone();
    for (i, row) in t.iter().enumerate() {
        let cb = basis.get(i).and_then(|b| cost.get(*b)).copied().unwrap_or(0.0);
        if cb != 0.0 {
            for (v, x) in obj.iter_mut().zip(row) {
                *v -= cb * x;
            }
        }
    }
    let allowed: Vec<bool> = (0..width).map(|j| !is_art(j)).collect();
    let step = simplex(&mut t, &mut basis, &mut obj, &allowed, Pass::PhaseTwo(&fine), budget);
    if matches!(step, Step::Limit) {
        return (Outcome::Limit, None);
    }
    let mut y = vec![0.0; width];
    for (i, row) in t.iter().enumerate() {
        if let (Some(b), Some(v)) = (basis.get(i), row.get(width))
            && let Some(e) = y.get_mut(*b)
        {
            *e = *v;
        }
    }
    // Pivots on tiny coefficients after Phase I can amplify residuals that passed its row check.
    // An unbounded ray only counts when it starts from a point that satisfies the rows.
    if check.violates(y.get(..ny).unwrap_or(&[])) {
        return (Outcome::Infeasible, None);
    }
    if matches!(step, Step::Unbounded) {
        return (Outcome::Unbounded, None);
    }
    let mut x = offset;
    for (k, mp) in cols.iter().enumerate() {
        if let Some(e) = x.get_mut(mp.var) {
            *e += mp.sign * y.get(k).copied().unwrap_or(0.0);
        }
    }
    let val: f64 = c.iter().zip(&x).map(|(a, b)| a * b).sum();
    let tableau = FinalTableau { t, basis, obj, width, first_art: ny + n_slack, cols, ident, flipped };
    (Outcome::Solved(x, val, true), Some(tableau))
}

/// The LP to minimise for `goal`, from the linearised model: the costs, and the rows
/// (coefficients, sense, right side) in the order of `model_rows`.
pub(super) fn linear_program(goal: Goal, cf: &[f64], f_const: f64, lin: &[(Vec<f64>, f64)], model_rows: &[Row]) -> (Vec<f64>, Vec<LpRow>) {
    let mut rows: Vec<LpRow> = lin.iter().zip(model_rows).map(|((a, k), r)| (a.clone(), r.sense, -k)).collect();
    let c = match goal {
        Goal::Max => cf.iter().map(|v| -v).collect(),
        Goal::Min => cf.to_vec(),
        Goal::Value(v) => {
            rows.push((cf.to_vec(), Sense::Eq, v - f_const));
            vec![0.0; cf.len()]
        }
    };
    (c, rows)
}

/// The linear program Simplex LP solves: the model linearised at `x0`, its objective
/// coefficients, the costs, constant offset, and rows for the goal, and the work limit for its size.
pub(super) struct SimplexProgram {
    pub(super) cf: Vec<f64>,
    pub(super) c: Vec<f64>,
    pub(super) obj_offset: f64,
    pub(super) rows: Vec<LpRow>,
    /// Per row, the size of the cell values its coefficients were differenced from.
    pub(super) cell_size: Vec<f64>,
    pub(super) work: u64,
}

/// Builds the [`SimplexProgram`] at `x0`. The solve and the Sensitivity report both build it
/// here from the start values, so the report's solve repeats the solve's pivots and returns the
/// same vertex: linearising at another point changes the coefficients in their last bits, and
/// that can break a tie between pivots the other way.
pub(super) fn simplex_program(ev: &mut Evaluator, goal: Goal, x0: &[f64]) -> std::result::Result<SimplexProgram, &'static str> {
    let ((cf, f_const), lin, size) = linearize(ev, x0)?;
    let (c, rows) = linear_program(goal, &cf, f_const, &lin, &ev.rows);
    // A `Value` goal's row is the objective cell; any bound rows come after these and have none.
    let keep = if matches!(goal, Goal::Value(_)) { size.len() } else { lin.len() };
    let cell_size: Vec<f64> = size.into_iter().take(keep).collect();
    let obj_offset = match goal {
        Goal::Max => -f_const,
        Goal::Min => f_const,
        Goal::Value(_) => 0.0,
    };
    let size = (rows.len() as u64 + 2 * x0.len() as u64 + 1) * (4 * x0.len() as u64 + 2 * rows.len() as u64 + 1);
    Ok(SimplexProgram { cf, c, obj_offset, rows, cell_size, work: LP_WORK.max(size) })
}

/// Linearises the model at `x0` (n + 1 evaluations) and checks it at one more point. Returns the
/// objective gradient and constant, and per row the gradient and constant of `lhs − rhs`.
pub(super) fn linearize(ev: &mut Evaluator, x0: &[f64]) -> std::result::Result<Linearized, &'static str> {
    let n = x0.len();
    let p0 = ev.eval(x0).ok_or("budget")?;
    if !p0.f.is_finite() || p0.g.iter().any(|v| !v.is_finite()) {
        return Err("error");
    }
    let mut cf = vec![0.0; n];
    let mut ga = vec![vec![0.0; n]; p0.g.len()];
    for j in 0..n {
        let mut x = x0.to_vec();
        if let Some(v) = x.get_mut(j) {
            *v += 1.0;
        }
        let p = ev.eval(&x).ok_or("budget")?;
        if let Some(v) = cf.get_mut(j) {
            *v = p.f - p0.f;
        }
        for (row, (gi, g0)) in ga.iter_mut().zip(p.g.iter().zip(&p0.g)) {
            if let Some(v) = row.get_mut(j) {
                *v = gi - g0;
            }
        }
    }
    let dot = |a: &[f64], x: &[f64]| a.iter().zip(x).map(|(p, q)| p * q).sum::<f64>();
    let f_const = p0.f - dot(&cf, x0);
    let rows: Vec<(Vec<f64>, f64)> = ga.into_iter().zip(&p0.g).map(|(a, g0)| (a.clone(), g0 - dot(&a, x0))).collect();
    // Linearity check at a spread-out point.
    let xt: Vec<f64> =
        x0.iter().enumerate().map(|(j, v)| v + if j % 2 == 0 { 1.7 + 0.3 * (j % 5) as f64 } else { -0.6 - 0.2 * (j % 3) as f64 }).collect();
    let pt = ev.eval(&xt).ok_or("budget")?;
    let close = |actual: f64, pred: f64, terms: f64| actual.is_finite() && (actual - pred).abs() <= 1e-6 * (1.0 + actual.abs() + terms);
    let terms = |a: &[f64]| a.iter().zip(&xt).map(|(p, q)| (p * q).abs()).sum::<f64>();
    if !close(pt.f, f_const + dot(&cf, &xt), terms(&cf)) {
        return Err("nonlinear");
    }
    for ((a, k), g) in rows.iter().zip(&pt.g) {
        if !close(*g, k + dot(a, &xt), terms(a)) {
            return Err("nonlinear");
        }
    }
    let mut size = p0.size;
    size.push(p0.f.abs());
    Ok(((cf, f_const), rows, size))
}
