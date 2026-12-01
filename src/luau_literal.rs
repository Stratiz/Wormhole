//! Converts JSON / TOML data into Luau source (`return { ... }`), matching how
//! Rojo turns `.json` and `.toml` files into ModuleScripts.

use std::fmt::Write;

use serde_json::Value as Json;

pub fn json_module(value: &Json) -> String {
    let mut out = String::from("return ");
    write_json(&mut out, value, 0);
    out.push('\n');
    out
}

pub fn toml_module(value: &toml::Value) -> String {
    let mut out = String::from("return ");
    write_toml(&mut out, value, 0);
    out.push('\n');
    out
}

fn indent(out: &mut String, depth: usize) {
    for _ in 0..depth {
        out.push('\t');
    }
}

fn write_json(out: &mut String, value: &Json, depth: usize) {
    match value {
        Json::Null => out.push_str("nil"),
        Json::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Json::Number(n) => {
            if let Some(f) = n.as_f64() {
                write_number(out, f, n.is_i64() || n.is_u64(), &n.to_string());
            } else {
                out.push_str(&n.to_string());
            }
        }
        Json::String(s) => write_string(out, s),
        Json::Array(items) => {
            if items.is_empty() {
                out.push_str("{}");
                return;
            }
            out.push_str("{\n");
            for item in items {
                indent(out, depth + 1);
                write_json(out, item, depth + 1);
                out.push_str(",\n");
            }
            indent(out, depth);
            out.push('}');
        }
        Json::Object(map) => {
            if map.is_empty() {
                out.push_str("{}");
                return;
            }
            out.push_str("{\n");
            for (key, item) in map {
                indent(out, depth + 1);
                write_key(out, key);
                out.push_str(" = ");
                write_json(out, item, depth + 1);
                out.push_str(",\n");
            }
            indent(out, depth);
            out.push('}');
        }
    }
}

fn write_toml(out: &mut String, value: &toml::Value, depth: usize) {
    match value {
        toml::Value::String(s) => write_string(out, s),
        toml::Value::Integer(i) => {
            let _ = write!(out, "{i}");
        }
        toml::Value::Float(f) => write_number(out, *f, false, &f.to_string()),
        toml::Value::Boolean(b) => out.push_str(if *b { "true" } else { "false" }),
        toml::Value::Datetime(dt) => write_string(out, &dt.to_string()),
        toml::Value::Array(items) => {
            if items.is_empty() {
                out.push_str("{}");
                return;
            }
            out.push_str("{\n");
            for item in items {
                indent(out, depth + 1);
                write_toml(out, item, depth + 1);
                out.push_str(",\n");
            }
            indent(out, depth);
            out.push('}');
        }
        toml::Value::Table(map) => {
            if map.is_empty() {
                out.push_str("{}");
                return;
            }
            out.push_str("{\n");
            for (key, item) in map {
                indent(out, depth + 1);
                write_key(out, key);
                out.push_str(" = ");
                write_toml(out, item, depth + 1);
                out.push_str(",\n");
            }
            indent(out, depth);
            out.push('}');
        }
    }
}

fn write_number(out: &mut String, f: f64, is_integer: bool, display: &str) {
    if f.is_nan() {
        out.push_str("0 / 0");
    } else if f.is_infinite() {
        out.push_str(if f > 0.0 { "math.huge" } else { "-math.huge" });
    } else if is_integer {
        out.push_str(display);
    } else {
        let _ = write!(out, "{f:?}");
    }
}

fn is_identifier(key: &str) -> bool {
    const KEYWORDS: &[&str] = &[
        "and", "break", "do", "else", "elseif", "end", "false", "for", "function", "if", "in",
        "local", "nil", "not", "or", "repeat", "return", "then", "true", "until", "while",
        "continue", "export", "type",
    ];
    let mut chars = key.chars();
    match chars.next() {
        Some(c) if c.is_ascii_alphabetic() || c == '_' => {}
        _ => return false,
    }
    chars.all(|c| c.is_ascii_alphanumeric() || c == '_') && !KEYWORDS.contains(&key)
}

fn write_key(out: &mut String, key: &str) {
    if is_identifier(key) {
        out.push_str(key);
    } else {
        out.push('[');
        write_string(out, key);
        out.push(']');
    }
}

fn write_string(out: &mut String, s: &str) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\0' => out.push_str("\\0"),
            c if (c as u32) < 0x20 || c as u32 == 0x7f => {
                let _ = write!(out, "\\{}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_to_luau() {
        let value: Json = serde_json::from_str(
            r#"{"a": 1, "b c": [true, null, 1.5], "type": "x\"y", "nested": {}}"#,
        )
        .unwrap();
        assert_eq!(
            json_module(&value),
            "return {\n\ta = 1,\n\t[\"b c\"] = {\n\t\ttrue,\n\t\tnil,\n\t\t1.5,\n\t},\n\t[\"type\"] = \"x\\\"y\",\n\tnested = {},\n}\n"
        );
    }

    #[test]
    fn toml_to_luau() {
        let value: toml::Value = toml::from_str("name = \"x\"\n[tbl]\nn = 2\n").unwrap();
        assert_eq!(
            toml_module(&value),
            "return {\n\tname = \"x\",\n\ttbl = {\n\t\tn = 2,\n\t},\n}\n"
        );
    }
}
