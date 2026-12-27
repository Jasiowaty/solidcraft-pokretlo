#![cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]

use serde_json::Value;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldErr {
    pub field: &'static str,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DialParams {
    pub outer_diameter: f64,
    pub bore_diameter: f64,
    pub width: f64,
    pub axis: String,
}

pub fn round(v: f64) -> f64 {
    let r = (v * 1e9).round() / 1e9;
    if r == 0.0 { 0.0 } else { r }
}

fn read_number(
    params: &Value,
    key: &'static str,
    default: f64,
    min: f64,
    max: f64,
) -> Result<f64, FieldErr> {
    match params.get(key) {
        None | Some(Value::Null) => Ok(default),
        Some(v) => {
            let n = v.as_f64().ok_or_else(|| FieldErr {
                field: key,
                reason: "musi być liczbą".to_string(),
            })?;
            if n.is_finite() && n >= min && n <= max {
                Ok(n)
            } else {
                Err(FieldErr {
                    field: key,
                    reason: format!("musi mieścić się między {min} a {max} mm"),
                })
            }
        }
    }
}

fn read_axis(params: &Value) -> Result<String, FieldErr> {
    match params.get("axis") {
        None | Some(Value::Null) => Ok("z".to_string()),
        Some(v) => {
            let s = v.as_str().ok_or_else(|| FieldErr {
                field: "axis",
                reason: "musi być tekstem".to_string(),
            })?;
            if s == "z" || s == "x" {
                Ok(s.to_string())
            } else {
                Err(FieldErr {
                    field: "axis",
                    reason: "dozwolone wartości to \"z\" lub \"x\"".to_string(),
                })
            }
        }
    }
}

pub fn parse_params(params: &Value) -> Result<DialParams, FieldErr> {
    let outer_diameter = read_number(params, "outer_diameter", 50.0, 10.0, 300.0)?;
    let bore_diameter = read_number(params, "bore_diameter", 10.0, 0.0, 280.0)?;
    let width = read_number(params, "width", 20.0, 5.0, 200.0)?;
    let axis = read_axis(params)?;

    if bore_diameter > 0.0 && outer_diameter - bore_diameter < 2.0 - 1e-9 {
        return Err(FieldErr {
            field: "bore_diameter",
            reason: "średnica otworu musi być co najmniej o 2 mm mniejsza od średnicy zewnętrznej"
                .to_string(),
        });
    }

    Ok(DialParams {
        outer_diameter,
        bore_diameter,
        width,
        axis,
    })
}

pub fn next_origin_x(measure: &Value, outer_diameter: f64, horizontal: bool) -> f64 {
    let max_x = measure
        .get("bodies")
        .and_then(Value::as_array)
        .and_then(|arr| {
            arr.iter()
                .filter_map(|b| b.get("bbox")?.get("max")?.get(0)?.as_f64())
                .reduce(f64::max)
        });
    match max_x {
        None => 0.0,
        Some(x) => {
            if horizontal {
                round(x + 10.0)
            } else {
                round(x + 10.0 + outer_diameter / 2.0)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn default_params_are_valid() {
        let p = parse_params(&json!({})).unwrap();
        assert_eq!(p.outer_diameter, 50.0);
        assert_eq!(p.bore_diameter, 10.0);
        assert_eq!(p.width, 20.0);
        assert_eq!(p.axis, "z");
    }

    #[test]
    fn rejects_bore_too_large() {
        let err = parse_params(&json!({"outer_diameter": 20.0, "bore_diameter": 19.0}));
        assert!(err.is_err());
    }
}

#[cfg(target_arch = "wasm32")]
mod component {
    wit_bindgen::generate!({ path: "wit", world: "command-plugin" });

    use craft::plugin::commands;
    use craft::plugin::types::{FieldFailure, PluginError};
    use exports::craft::plugin::entry::Guest;
    use serde_json::{Value, json};

    use crate::{FieldErr, next_origin_x, parse_params, round};

    struct Plugin;

    impl Guest for Plugin {
        fn execute(entry: String, params: String) -> Result<String, PluginError> {
            let params: Value =
                serde_json::from_str(&params).map_err(|e| invalid("params", e.to_string()))?;
            let result = match entry.as_str() {
                "pokretlo" => run_dial(&params),
                other => Err(invalid("entry", format!("Nieznane polecenie: {other}"))),
            };
            if result.is_ok() {
                let _ = commands::run("view.fit", "{}");
            }
            result
        }
    }

    fn run_dial(params: &Value) -> Result<String, PluginError> {
        let p = parse_params(params).map_err(from_err)?;
        let measure_text = commands::run("inspect.measure", "{}")?;
        let measure: Value = serde_json::from_str(&measure_text).unwrap_or_else(|_| json!({}));

        let horizontal = p.axis == "x";
        let origin_x = next_origin_x(&measure, p.outer_diameter, horizontal);
        let axis_vec = if horizontal {
            [1.0, 0.0, 0.0]
        } else {
            [0.0, 0.0, 1.0]
        };
        let wanted_name = free_name("Pokretlo", &measure);

        let body_args = json!({
            "base": [origin_x, 0.0, 0.0].map(round),
            "diameter": round(p.outer_diameter),
            "height": round(p.width),
            "axis": axis_vec,
            "body_name": wanted_name,
        });
        let created_reply = commands::run("solid.cylinder", &body_args.to_string())?;
        let body_name = created_body_name(&created_reply, &wanted_name);

        if p.bore_diameter > 0.0 {
            let hole_base = if horizontal {
                [origin_x - 1.0, 0.0, 0.0]
            } else {
                [origin_x, 0.0, -1.0]
            };
            let hole_args = json!({
                "base": hole_base.map(round),
                "diameter": round(p.bore_diameter),
                "height": round(p.width + 2.0),
                "axis": axis_vec,
                "operation": "cut",
                "targets": [body_name],
            });
            commands::run("solid.cylinder", &hole_args.to_string())?;
        }

        Ok(json!({
            "body": body_name,
            "outer_diameter_mm": round(p.outer_diameter),
            "bore_diameter_mm": round(p.bore_diameter),
            "width_mm": round(p.width),
            "axis": p.axis,
        })
        .to_string())
    }

    fn free_name(wanted: &str, measure: &Value) -> String {
        let taken: Vec<&str> = measure
            .get("bodies")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|b| b.get("name").and_then(Value::as_str))
                    .collect()
            })
            .unwrap_or_default();
        if !taken.contains(&wanted) {
            return wanted.to_string();
        }
        for n in 2..1000 {
            let candidate = format!("{wanted}_{n}");
            if !taken.contains(&candidate.as_str()) {
                return candidate;
            }
        }
        wanted.to_string()
    }

    fn created_body_name(reply: &str, fallback: &str) -> String {
        serde_json::from_str::<Value>(reply)
            .ok()
            .and_then(|v| {
                v.get("created_bodies")?
                    .get(0)?
                    .as_str()
                    .map(str::to_string)
            })
            .unwrap_or_else(|| fallback.to_string())
    }

    fn from_err(e: FieldErr) -> PluginError {
        invalid(e.field, e.reason)
    }

    fn invalid(field: &str, reason: impl Into<String>) -> PluginError {
        PluginError::InvalidInput(FieldFailure {
            field: field.into(),
            reason: reason.into(),
        })
    }

    export!(Plugin);
}
