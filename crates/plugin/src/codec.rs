//! Cell values as JSON, both ways: `null` is an empty cell, an error is `{"e": "#N/A"}`, and a
//! range is a list of rows. What a plugin answers is untrusted: anything else is `#VALUE!`.

use gridcraft_core::{Array, CellError, Value, cap_text};
use serde_json::{Value as Json, json};

pub(crate) fn to_json(v: &Value) -> Json {
    match v {
        Value::Empty => Json::Null,
        // JSON has no NaN or infinity.
        Value::Number(n) => serde_json::Number::from_f64(*n).map_or_else(|| json!({"e": "#NUM!"}), Json::Number),
        Value::Text(s) => json!(&**s),
        Value::Bool(b) => json!(b),
        Value::Error(e) => json!({"e": e.as_str()}),
        Value::Array(a) => a.data.chunks(a.cols.max(1)).map(|row| row.iter().map(to_json).collect::<Json>()).collect(),
    }
}

fn cell(j: &Json) -> Option<Value> {
    Some(match j {
        Json::Null => Value::Empty,
        Json::Bool(b) => Value::Bool(*b),
        Json::Number(n) => Value::Number(n.as_f64().filter(|f| f.is_finite())?),
        Json::String(s) => Value::text(cap_text(s.clone())),
        Json::Object(o) if o.len() == 1 => Value::Error(*CellError::ALL.iter().find(|e| o.get("e").and_then(Json::as_str) == Some(e.as_str()))?),
        _ => return None,
    })
}

fn matrix(rows: &[Json]) -> Option<Value> {
    let cols = rows.first()?.as_array()?.len();
    let mut data = Vec::new();
    for row in rows {
        for c in row.as_array().filter(|r| r.len() == cols)? {
            data.push(cell(c)?);
        }
    }
    Array::new(rows.len(), cols, data).map(Value::from)
}

pub(crate) fn from_json(j: &Json) -> Value {
    let value = match j {
        Json::Array(rows) => matrix(rows),
        j => cell(j),
    };
    value.unwrap_or(Value::Error(CellError::Value))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_round_trip() {
        let cells =
            vec![Value::Empty, Value::Number(0.1 + 0.2), Value::Number(-1e300), Value::text(""), Value::Bool(true), Value::Error(CellError::NA)];
        for v in cells.iter().cloned().chain([Value::from(Array::new(3, 2, cells.clone()).unwrap())]) {
            let line = to_json(&v).to_string();
            assert_eq!(from_json(&serde_json::from_str(&line).unwrap()), v, "{line}");
        }
        assert_eq!(from_json(&to_json(&Value::Number(f64::NAN))), Value::Error(CellError::Num));
    }

    #[test]
    fn hostile_answers_are_value_errors() {
        for bad in [
            json!([]),
            json!([[]]),
            json!([1, 2]),
            json!([[1, 2], [3]]),
            json!([[1, [2]]]),
            json!({"e": 1}),
            json!({"e": "#NOPE"}),
            json!({"e": "#N/A", "extra": 1}),
            json!({}),
        ] {
            assert_eq!(from_json(&bad), Value::Error(CellError::Value), "{bad}");
        }
    }
}
