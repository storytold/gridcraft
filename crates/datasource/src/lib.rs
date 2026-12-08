//! Database drivers for Data › Get Data › From Database.
//!
//! [`provider`] returns the [`DataSource`] a native host installs in
//! `Session::data_source`. Each driver runs one query, honours `max_rows` and `timeout_secs`,
//! and reduces values to [`DbValue`]s. Native only: the engine and the web build never link it.
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]
#![forbid(unsafe_code)]

use std::sync::Arc;

pub use gridcraft_engine::datasource::redact;
use gridcraft_engine::datasource::{DataSource, DbOp, DbRequest, DbTable, DbValue, catalog_sql};

#[cfg(all(feature = "mysql", not(target_arch = "wasm32")))]
mod mysql_driver;
#[cfg(all(feature = "odbc", not(target_arch = "wasm32")))]
mod odbc_driver;
#[cfg(all(feature = "postgres", not(target_arch = "wasm32")))]
mod postgres_driver;
#[cfg(all(feature = "sqlite", not(target_arch = "wasm32")))]
mod sqlite_driver;
#[cfg(all(feature = "postgres", not(target_arch = "wasm32")))]
mod tls;

/// The data source with every driver this build has.
pub fn provider() -> DataSource {
    Arc::new(run)
}

/// Runs `req` with its driver.
pub fn run(req: &DbRequest) -> Result<DbTable, String> {
    log::info!("data.fromDatabase: {} {:?} on {}", req.driver, req.op, redact(&req.connection));
    // Tables and columns come from the catalog views, so those drivers only ever run SQL.
    if let Some(sql) = catalog_sql(&req.driver, &req.op) {
        return run(&DbRequest { query: sql, op: DbOp::Query, ..req.clone() });
    }
    match req.driver.as_str() {
        #[cfg(all(feature = "postgres", not(target_arch = "wasm32")))]
        "postgres" => postgres_driver::run(req),
        #[cfg(all(feature = "mysql", not(target_arch = "wasm32")))]
        "mysql" => mysql_driver::run(req),
        #[cfg(all(feature = "sqlite", not(target_arch = "wasm32")))]
        "sqlite" => sqlite_driver::run(req),
        #[cfg(all(feature = "odbc", not(target_arch = "wasm32")))]
        "odbc" => odbc_driver::run(req),
        #[cfg(not(all(feature = "postgres", not(target_arch = "wasm32"))))]
        "postgres" => Err(not_built_in("PostgreSQL")),
        #[cfg(not(all(feature = "mysql", not(target_arch = "wasm32"))))]
        "mysql" => Err(not_built_in("MySQL")),
        #[cfg(not(all(feature = "sqlite", not(target_arch = "wasm32"))))]
        "sqlite" => Err(not_built_in("SQLite")),
        #[cfg(not(all(feature = "odbc", not(target_arch = "wasm32"))))]
        "odbc" => Err(not_built_in("ODBC")),
        other => Err(format!("Unknown database driver `{other}`.")),
    }
}

/// The error for a driver left out of this build (see the crate's cargo features).
#[cfg_attr(all(feature = "postgres", feature = "mysql", feature = "sqlite", feature = "odbc", not(target_arch = "wasm32")), allow(dead_code))]
fn not_built_in(driver: &str) -> String {
    format!("{driver} support was not compiled into this build.")
}

/// Significant digits a decimal may have to become a number: any decimal of 15 digits comes back
/// unchanged from an `f64`.
const EXACT_DIGITS: usize = 15;
/// Integers beyond this lose digits as numbers; the engine keeps such `DbValue::Int`s as text too.
const MAX_EXACT_INT: f64 = 9_007_199_254_740_992.0;

/// A DECIMAL or NUMERIC value as a number when an `f64` keeps all its digits, else as its text,
/// so an import never changes a stored value (`9007199254740993`, `NaN`, `1e-400`, `1e400`).
pub fn decimal(s: &str) -> DbValue {
    let t = s.trim();
    let text = || DbValue::Text(t.to_string());
    let Ok(f) = t.parse::<f64>() else { return text() };
    // The coefficient's digits, without sign, point, exponent, or leading and trailing zeros.
    let coefficient = t.split(['e', 'E']).next().unwrap_or("");
    let digits: String = coefficient.chars().filter(char::is_ascii_digit).collect();
    let significant = digits.trim_start_matches('0').trim_end_matches('0');
    let big_integer = f.fract() == 0.0 && f.abs() > MAX_EXACT_INT;
    if !f.is_finite()
        || significant.len() > EXACT_DIGITS
        || big_integer
        || (f == 0.0 && !significant.is_empty())
        || (f != 0.0 && f.abs() < f64::MIN_POSITIVE)
    {
        return text();
    }
    DbValue::Float(f)
}

/// Text in ISO forms (`2024-01-05`, `2024-01-05 10:30:00.5`, `2024-01-05T10:30:00`, `10:30:00`) as a
/// date, date-time or time; anything else is `None`.
pub fn parse_temporal(s: &str) -> Option<DbValue> {
    let s = s.trim();
    let date = |d: &str| -> Option<(i32, u32, u32)> {
        let mut it = d.splitn(3, '-');
        let y: i32 = it.next()?.parse().ok()?;
        let m: u32 = it.next()?.parse().ok()?;
        let dd: u32 = it.next()?.parse().ok()?;
        (d.len() == 10 && (1..=12).contains(&m) && (1..=31).contains(&dd)).then_some((y, m, dd))
    };
    let time = |t: &str| -> Option<(u32, u32, f64)> {
        // Drop a trailing zone (`Z`, `+02`, `+02:00`).
        let t = t.trim_end_matches('Z');
        let t = match t.rfind(['+', '-']) {
            Some(i) if i >= 8 => &t[..i],
            _ => t,
        };
        let mut it = t.splitn(3, ':');
        let h: u32 = it.next()?.parse().ok()?;
        let m: u32 = it.next()?.parse().ok()?;
        let sec: f64 = it.next().map_or(Some(0.0), |x| x.parse().ok())?;
        (h < 24 && m < 60 && (0.0..61.0).contains(&sec)).then_some((h, m, sec))
    };
    if let Some((y, m, d)) = date(s) {
        return Some(DbValue::Date(y, m, d));
    }
    if let Some((d, t)) = s.get(..10).zip(s.get(11..))
        && matches!(s.as_bytes().get(10), Some(b' ' | b'T'))
    {
        let (y, mo, dd) = date(d)?;
        let (h, mi, sec) = time(t)?;
        return Some(DbValue::DateTime(y, mo, dd, h, mi, sec));
    }
    let (h, m, sec) = time(s)?;
    Some(DbValue::Time(h, m, sec))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redact_hides_passwords() {
        assert_eq!(redact("postgres://bob:hunter2@db:5432/x"), "postgres://bob:***@db:5432/x");
        assert_eq!(redact("mysql://bob@db/x"), "mysql://bob@db/x");
        assert_eq!(redact("DSN=Sales;UID=bob;PWD=hunter2"), "DSN=Sales;UID=bob;PWD=***");
        assert_eq!(redact("host=db password=x user=bob"), "host=db password=*** user=bob");
        assert_eq!(redact("Driver={X};Pwd=a;b"), "Driver={X};Pwd=***;b");
        assert_eq!(redact("postgres://u@h/db?password=x"), "postgres://u@h/db?password=***");
        assert_eq!(redact("postgres://u@h/db?sslmode=disable&password=x"), "postgres://u@h/db?sslmode=disable&password=***");
        // Blanks around `=` are allowed, so they must not hide a password.
        assert_eq!(redact("host=db password = x user=bob"), "host=db password = *** user=bob");
        assert_eq!(redact("DSN=Sales;UID=bob;PWD =hunter2"), "DSN=Sales;UID=bob;PWD =***");
        assert_eq!(redact("host=db password\t=\tx"), "host=db password\t=\t***");
        // A key that only starts like one is left alone.
        assert_eq!(redact("host=db passwordless=1 pwdx = 2"), "host=db passwordless=1 pwdx = 2");
    }

    #[test]
    fn decimals_keep_every_digit() {
        assert_eq!(decimal("9007199254740993"), DbValue::Text("9007199254740993".into()));
        assert_eq!(decimal("123456789012345"), DbValue::Float(123_456_789_012_345.0));
        assert_eq!(decimal("1234567890123456"), DbValue::Text("1234567890123456".into()));
        assert_eq!(decimal("0.000123456789012345"), DbValue::Float(0.000_123_456_789_012_345));
        assert_eq!(decimal("-12.50"), DbValue::Float(-12.5));
        // Integers beyond 2^53, in any form or sign, even ones an f64 would hold exactly.
        for kept in [
            "1000000000000010000",
            "-1000000000000010000",
            "-9007199254740993",
            "10000000000000000000",
            "1000000000000010000.0",
            "1.00000000000001e18",
            "-1E19",
        ] {
            assert_eq!(decimal(kept), DbValue::Text(kept.into()), "{kept}");
        }
        assert_eq!(decimal("9007199254740992"), DbValue::Text("9007199254740992".into()), "16 digits");
        assert_eq!(decimal("9007199254740000"), DbValue::Float(9_007_199_254_740_000.0));
        assert_eq!(decimal("-1e15"), DbValue::Float(-1e15));
        assert_eq!(decimal("1.5e3"), DbValue::Float(1500.0));
        // Fractional values: as before.
        assert_eq!(decimal("12345678901234.5"), DbValue::Float(12_345_678_901_234.5));
        assert_eq!(decimal("-0.000001"), DbValue::Float(-0.000_001));
        assert_eq!(decimal("0.000"), DbValue::Float(0.0));
        for kept in ["1e400", "-1e400", "1e-400", "2e-310", "NaN", "Infinity", "abc"] {
            assert_eq!(decimal(kept), DbValue::Text(kept.into()), "{kept}");
        }
    }

    #[test]
    fn temporal_text() {
        assert_eq!(parse_temporal("2024-01-05"), Some(DbValue::Date(2024, 1, 5)));
        assert_eq!(parse_temporal("2024-01-05 10:30:15.5"), Some(DbValue::DateTime(2024, 1, 5, 10, 30, 15.5)));
        assert_eq!(parse_temporal("2024-01-05T10:30:00Z"), Some(DbValue::DateTime(2024, 1, 5, 10, 30, 0.0)));
        assert_eq!(parse_temporal("2024-01-05 10:30:00+02:00"), Some(DbValue::DateTime(2024, 1, 5, 10, 30, 0.0)));
        assert_eq!(parse_temporal("10:30"), Some(DbValue::Time(10, 30, 0.0)));
        assert_eq!(parse_temporal("hello"), None);
        assert_eq!(parse_temporal("2024-13-01"), None);
        assert_eq!(parse_temporal("12345"), None);
    }

    #[test]
    fn drivers_left_out_and_unknown_driver_are_errors() {
        let req = DbRequest {
            driver: "nope".into(),
            connection: String::new(),
            password: None,
            user: None,
            query: "q".into(),
            max_rows: 10,
            timeout_secs: 1,
            op: DbOp::Query,
        };
        assert!(run(&req).is_err());
        for (driver, built) in [
            ("postgres", cfg!(feature = "postgres")),
            ("mysql", cfg!(feature = "mysql")),
            ("sqlite", cfg!(feature = "sqlite")),
            ("odbc", cfg!(feature = "odbc")),
        ] {
            if !built {
                assert!(run(&DbRequest { driver: driver.into(), ..req.clone() }).unwrap_err().contains("not compiled"), "{driver}");
            }
        }
    }
}
