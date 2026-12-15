use super::{Arg, CellError, Ctx, MAX_CELLS, R, Value, array_val, as_array, check_size, num, num_val, to_sig_digits};

// ---------------------------------------------------------------------------------------------
// Matrices

/// A numeric matrix (every element must be a number, else `#VALUE!`).
fn matrix(v: &Value) -> R<(usize, usize, Vec<f64>)> {
    let arr = as_array(v);
    let mut out = Vec::with_capacity(arr.data.len());
    for x in arr.iter() {
        match x {
            Value::Number(n) => out.push(*n),
            Value::Error(e) => return Err(*e),
            _ => return Err(CellError::Value),
        }
    }
    Ok((arr.rows, arr.cols, out))
}

fn to_value_array(rows: usize, cols: usize, data: Vec<f64>) -> R<Value> {
    let vals = data.into_iter().map(|x| if x.is_finite() { Value::Number(x) } else { Value::Error(CellError::Num) }).collect();
    array_val(rows, cols, vals)
}

pub(super) fn mmult(a: &[Arg], _c: &mut dyn Ctx) -> R<Value> {
    let (ar, ac, ad) = matrix(&crate::util::arg(a, 0)?.value)?;
    let (br, bc, bd) = matrix(&crate::util::arg(a, 1)?.value)?;
    if ac != br {
        return Err(CellError::Value);
    }
    if ar.saturating_mul(bc) > MAX_CELLS || ar.saturating_mul(bc).saturating_mul(ac) > 2_000_000_000 {
        return Err(CellError::Num);
    }
    let mut out = vec![0.0; ar * bc];
    for i in 0..ar {
        for k in 0..ac {
            let x = ad.get(i * ac + k).copied().unwrap_or(0.0);
            if x == 0.0 {
                continue;
            }
            for j in 0..bc {
                if let (Some(o), Some(y)) = (out.get_mut(i * bc + j), bd.get(k * bc + j)) {
                    *o += x * y;
                }
            }
        }
    }
    to_value_array(ar, bc, out)
}

/// LU decomposition with partial pivoting; returns (lu, perm, sign) or None when singular.
fn square(a: &[Arg]) -> R<(usize, Vec<f64>)> {
    let (r, c, d) = matrix(&crate::util::arg(a, 0)?.value)?;
    if r != c {
        return Err(CellError::Value);
    }
    if r > 2000 {
        return Err(CellError::Num);
    }
    Ok((r, d))
}

fn determinant(n: usize, mut m: Vec<f64>) -> f64 {
    let mut det = 1.0;
    for col in 0..n {
        let mut piv = col;
        let mut best = 0.0;
        for row in col..n {
            let v = m.get(row * n + col).copied().unwrap_or(0.0).abs();
            if v > best {
                best = v;
                piv = row;
            }
        }
        if best == 0.0 {
            return 0.0;
        }
        if piv != col {
            for k in 0..n {
                m.swap(piv * n + k, col * n + k);
            }
            det = -det;
        }
        let p = m.get(col * n + col).copied().unwrap_or(0.0);
        det *= p;
        for row in col + 1..n {
            let f = m.get(row * n + col).copied().unwrap_or(0.0) / p;
            if f == 0.0 {
                continue;
            }
            for k in col..n {
                let v = m.get(col * n + k).copied().unwrap_or(0.0);
                if let Some(x) = m.get_mut(row * n + k) {
                    *x -= f * v;
                }
            }
        }
    }
    det
}

pub(super) fn mdeterm(a: &[Arg], _c: &mut dyn Ctx) -> R<Value> {
    let (n, m) = square(a)?;
    let d = determinant(n, m);
    // Tidy results that should be integers (e.g. 0.9999999999999998 → 1).
    num_val(if d.abs() > 1e-300 { to_sig_digits(d, 15) } else { d })
}

/// LU decomposition with partial pivoting, then one forward and one back substitution per column
/// of the identity, like Excel (and LAPACK). Only an exactly zero pivot is singular (#NUM!): a
/// matrix that is singular on paper but leaves a tiny non-zero pivot after rounding, such as
/// {1,2,3;4,5,6;7,8,9}, gives a huge inverse as in Excel.
///
/// The substitutions only visit non-zero factors (and a forward step only starts at the row
/// where the identity column has its 1), keeping the solve quadratic for identity and diagonal
/// matrices and when the LU factors have only O(n) nonzero entries. A zero factor never multiplies
/// an overflowed value (`0 * inf`), which would turn unrelated inverse entries into #NUM!.
pub(super) fn minverse(a: &[Arg], _c: &mut dyn Ctx) -> R<Value> {
    let (n, mut m) = square(a)?;
    let scale = m.iter().fold(0.0f64, |acc, x| acc.max(x.abs())).max(1e-300);
    let mut perm: Vec<usize> = (0..n).collect();
    for col in 0..n {
        let mut piv = col;
        let mut best = 0.0;
        for row in col..n {
            let v = m.get(row * n + col).copied().unwrap_or(0.0).abs();
            if v > best {
                best = v;
                piv = row;
            }
        }
        if best == 0.0 {
            return Err(CellError::Num);
        }
        if piv != col {
            swap_rows(&mut m, n, piv, col, 0);
            perm.swap(piv, col);
        }
        let p = m.get(col * n + col).copied().unwrap_or(1.0);
        for row in col + 1..n {
            let f = m.get(row * n + col).copied().unwrap_or(0.0) / p;
            if let Some(x) = m.get_mut(row * n + col) {
                *x = f;
            }
            if f != 0.0 {
                sub_row(&mut m, n, row, col, col + 1, f);
            }
        }
    }
    let lower = Factors::lower_columns(&m, n);
    let upper = Factors::upper_rows(&m, n);
    // Row of the identity column `c` that holds its 1 after the row swaps.
    let mut one_row = vec![0; n];
    for (row, &c) in perm.iter().enumerate() {
        if let Some(x) = one_row.get_mut(c) {
            *x = row;
        }
    }
    // Column `c` of the inverse is row `c` here, so each result is one contiguous copy.
    let mut inv_t = vec![0.0; n * n];
    let mut y = vec![0.0; n];
    for (c, &start) in one_row.iter().enumerate() {
        y.fill(0.0);
        if let Some(x) = y.get_mut(start) {
            *x = 1.0;
        }
        // L y = P e_c: every row above `start` stays 0, and a zero y[j] changes nothing.
        for j in start..n {
            let yj = y.get(j).copied().unwrap_or(0.0);
            if yj == 0.0 {
                continue;
            }
            for &(i, l) in lower.line(j) {
                if let Some(x) = y.get_mut(i) {
                    *x -= l * yj;
                }
            }
        }
        // U x = y, from the last row up.
        for i in (0..n).rev() {
            let mut v = y.get(i).copied().unwrap_or(0.0);
            for &(j, u) in upper.line(i) {
                v -= u * y.get(j).copied().unwrap_or(0.0);
            }
            v /= m.get(i * n + i).copied().unwrap_or(1.0);
            if let Some(x) = y.get_mut(i) {
                *x = v;
            }
        }
        if let Some(col) = inv_t.get_mut(c * n..(c + 1) * n) {
            col.copy_from_slice(&y);
        }
    }
    // Rounding noise in the inverse scales with 1/scale of the input matrix.
    let noise = 1e-15 / scale;
    let mut inv = vec![0.0; n * n];
    for (c, col) in inv_t.chunks_exact(n.max(1)).enumerate() {
        for (i, &x) in col.iter().enumerate() {
            if let Some(o) = inv.get_mut(i * n + c) {
                *o = if x.abs() < noise { 0.0 } else { x };
            }
        }
    }
    to_value_array(n, n, inv)
}

/// The non-zero entries of one triangle of an LU matrix, line by line, each line in ascending
/// order of the other index.
struct Factors {
    start: Vec<usize>,
    entries: Vec<(usize, f64)>,
}

#[cfg(test)]
thread_local! {
    pub(super) static FACTOR_VISITS: std::cell::Cell<(usize, usize)> = const { std::cell::Cell::new((0, 0)) };
}

impl Factors {
    /// Rows of the strict upper triangle: line `i` holds `(column, value)`.
    fn upper_rows(m: &[f64], n: usize) -> Self {
        let mut start = Vec::with_capacity(n + 1);
        let mut entries = Vec::new();
        for (i, row) in m.chunks_exact(n.max(1)).enumerate() {
            start.push(entries.len());
            let right = row.get(i + 1..).unwrap_or_default();
            entries.extend(right.iter().enumerate().filter(|(_, v)| **v != 0.0).map(|(k, &v)| (i + 1 + k, v)));
        }
        start.push(entries.len());
        Self { start, entries }
    }

    /// Columns of the strict lower triangle: line `j` holds `(row, value)`. Two sequential passes
    /// over the rows (count, then fill) instead of one strided walk down each column.
    fn lower_columns(m: &[f64], n: usize) -> Self {
        let mut start = vec![0; n + 1];
        for (i, row) in m.chunks_exact(n.max(1)).enumerate() {
            for (j, _) in row.iter().take(i).enumerate().filter(|(_, v)| **v != 0.0) {
                if let Some(c) = start.get_mut(j + 1) {
                    *c += 1;
                }
            }
        }
        for j in 0..n {
            let prev = start.get(j).copied().unwrap_or(0);
            if let Some(c) = start.get_mut(j + 1) {
                *c += prev;
            }
        }
        let mut next: Vec<usize> = start.iter().take(n).copied().collect();
        let mut entries = vec![(0, 0.0); start.last().copied().unwrap_or(0)];
        for (i, row) in m.chunks_exact(n.max(1)).enumerate() {
            for (j, &v) in row.iter().take(i).enumerate().filter(|(_, v)| **v != 0.0) {
                if let Some(pos) = next.get_mut(j)
                    && let Some(e) = entries.get_mut(*pos)
                {
                    *e = (i, v);
                    *pos += 1;
                }
            }
        }
        Self { start, entries }
    }

    fn line(&self, line: usize) -> &[(usize, f64)] {
        let range = self.start.get(line).copied().unwrap_or(0)..self.start.get(line + 1).copied().unwrap_or(0);
        let entries = self.entries.get(range).unwrap_or_default();
        #[cfg(test)]
        FACTOR_VISITS.with(|visits| {
            let (lines, factors) = visits.get();
            visits.set((lines + 1, factors + entries.len()));
        });
        entries
    }
}

/// Swaps columns `from..n` of rows `a` and `b` of the row-major `n`-wide matrix `data`.
fn swap_rows(data: &mut [f64], n: usize, a: usize, b: usize, from: usize) {
    let (lo, hi) = (a.min(b), a.max(b));
    if let Some((top, bottom)) = data.split_at_mut_checked(hi * n)
        && let (Some(x), Some(y)) = (top.get_mut(lo * n + from..(lo + 1) * n), bottom.get_mut(from..n))
    {
        x.swap_with_slice(y);
    }
}

/// `row -= f * src` over columns `from..n` of the row-major `n`-wide matrix `data` (`row != src`).
fn sub_row(data: &mut [f64], n: usize, row: usize, src: usize, from: usize, f: f64) {
    let (dst, src) = if row < src {
        let Some((top, bottom)) = data.split_at_mut_checked(src * n) else { return };
        (top.get_mut(row * n + from..(row + 1) * n), bottom.get(from..n))
    } else {
        let Some((top, bottom)) = data.split_at_mut_checked(row * n) else { return };
        (bottom.get_mut(from..n), top.get(src * n + from..(src + 1) * n))
    };
    if let (Some(dst), Some(src)) = (dst, src) {
        for (x, v) in dst.iter_mut().zip(src) {
            *x -= f * v;
        }
    }
}

pub(super) fn munit(a: &[Arg], c: &mut dyn Ctx) -> R<Value> {
    let n = num(a, 0, c)?.trunc();
    let (r, _) = check_size(n, n)?;
    let mut data = vec![Value::Number(0.0); r * r];
    for i in 0..r {
        if let Some(x) = data.get_mut(i * r + i) {
            *x = Value::Number(1.0);
        }
    }
    array_val(r, r, data)
}
