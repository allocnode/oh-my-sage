//! Evaluate the gateway's expression elements as data, never by calling a shell.
use super::{Clock, Variables, id, scalar};
use crate::same_value;
use serde_json::{Value, json};

fn numeric(v: &Value) -> Option<f64> {
    v.as_f64().filter(|n| n.is_finite())
}

pub(super) fn predicate(p: &Value, actual: &Value) -> Option<bool> {
    let v = &p["v1"];
    let equal = |rhs: &Value| {
        if (actual.is_number() && rhs.is_number())
            || (actual.is_string() && rhs.is_string())
            || (actual.is_boolean() && rhs.is_boolean())
        {
            Some(same_value(actual, rhs))
        } else {
            None
        }
    };
    match p["operator"].as_str()? {
        "=" => equal(v),
        "!=" => Some(!equal(v)?),
        "<" => Some(numeric(actual)? < numeric(v)?),
        "<=" => Some(numeric(actual)? <= numeric(v)?),
        ">" => Some(numeric(actual)? > numeric(v)?),
        ">=" => Some(numeric(actual)? >= numeric(v)?),
        "between" => {
            let (a, b) = (numeric(v)?, numeric(&p["v2"])?);
            if a > b {
                return None;
            }
            Some((a..=b).contains(&numeric(actual)?))
        }
        "include" => {
            let array = v.as_array()?;
            if array.is_empty() {
                return None;
            }
            let mut ok = false;
            for item in array {
                ok |= equal(item)?
            }
            Some(ok)
        }
        _ => None,
    }
}

pub(super) fn output_value(p: &Value, vars: &Variables) -> Option<Value> {
    if let Some(v) = p.get("value") {
        return scalar(v).then(|| v.clone());
    }
    let v = vars.get(&id(p)?)?;
    if p["dtype"] == "boolean" {
        return match numeric(v) {
            Some(0.0) => Some(json!(false)),
            Some(1.0) => Some(json!(true)),
            _ => v.as_bool().map(Value::Bool),
        };
    }
    if p["dtype"] == "string" {
        return v.as_str().map(|s| json!(s));
    }
    let x = numeric(v)?;
    let min = p.get("min").map_or(Some(f64::NEG_INFINITY), numeric)?;
    let max = p.get("max").map_or(Some(f64::INFINITY), numeric)?;
    if x < min || x > max {
        return None;
    }
    if let Some(step) = p.get("step") {
        let s = numeric(step)?;
        if s <= 0. || !min.is_finite() {
            return None;
        }
        let scale = (x - min) / s;
        if !scale.is_finite() || (scale - scale.round()).abs() > 1e-7 {
            return None;
        }
    }
    Some(v.clone())
}

pub(super) fn evaluate(
    p: &Value,
    string: bool,
    vars: &Variables,
    clock: &Clock<'_>,
    at: u64,
) -> Option<Value> {
    let elements = p["elements"].as_array()?;
    if elements.is_empty() || elements.len() > 256 {
        return None;
    }
    let mut expr = String::new();
    for e in elements {
        let v = match e["type"].as_str()? {
            "const" => &e["value"],
            "var" => vars.get(&id(e)?)?,
            _ => return None,
        };
        if !string && e["type"] == "var" {
            // Typed variable operands cannot splice an arbitrary text expression.
            expr.push_str(&format!("({})", numeric(v)?));
        } else if let Some(s) = v.as_str() {
            if !string && s.contains('$') {
                return None;
            }
            expr.push_str(s);
        } else if v.is_number() || (string && v.is_boolean()) {
            expr.push_str(&v.to_string());
        } else {
            return None;
        }
        if expr.len() > 4096 {
            return None;
        }
    }
    if string {
        return Some(Value::String(expr));
    }
    let mut parser = Parser {
        rest: &expr,
        clock,
        at,
    };
    let value = parser.sum(0)?;
    if !parser.rest.trim().is_empty() || !value.is_finite() {
        return None;
    }
    if value.fract() == 0. && value.abs() <= 9_007_199_254_740_991. {
        Some(json!(value as i64))
    } else {
        Some(json!(value))
    }
}

struct Parser<'s, 'v> {
    rest: &'s str,
    clock: &'s Clock<'v>,
    at: u64,
}

impl Parser<'_, '_> {
    fn eat(&mut self, chr: char) -> bool {
        self.rest = self.rest.trim_start();
        if let Some(after) = self.rest.strip_prefix(chr) {
            self.rest = after;
            true
        } else {
            false
        }
    }
    fn sum(&mut self, depth: u8) -> Option<f64> {
        let mut n = self.product(depth)?;
        loop {
            if self.eat('+') {
                n += self.product(depth)?
            } else if self.eat('-') {
                n -= self.product(depth)?
            } else {
                break;
            }
            if !n.is_finite() {
                return None;
            }
        }
        Some(n)
    }
    fn product(&mut self, depth: u8) -> Option<f64> {
        let mut n = self.atom(depth)?;
        loop {
            if self.eat('*') {
                n *= self.atom(depth)?
            } else if self.eat('/') {
                n /= self.atom(depth)?
            } else if self.eat('%') {
                n %= self.atom(depth)?
            } else {
                break;
            }
            if !n.is_finite() {
                return None;
            }
        }
        Some(n)
    }
    fn atom(&mut self, depth: u8) -> Option<f64> {
        if depth > 24 {
            return None;
        }
        if self.eat('+') {
            return self.atom(depth + 1);
        }
        if self.eat('-') {
            return Some(-self.atom(depth + 1)?);
        }
        if self.eat('(') {
            let n = self.sum(depth + 1)?;
            return self.eat(')').then_some(n);
        }
        let prefix = self
            .rest
            .bytes()
            .take_while(u8::is_ascii_alphabetic)
            .count();
        if prefix > 0 {
            let name = &self.rest[..prefix];
            self.rest = &self.rest[prefix..];
            if !self.eat('(') {
                return None;
            }
            let mut args = Vec::new();
            if !self.eat(')') {
                loop {
                    if args.len() >= 32 {
                        return None;
                    }
                    args.push(self.sum(depth + 1)?);
                    if self.eat(')') {
                        break;
                    }
                    if !self.eat(',') {
                        return None;
                    }
                }
            }
            let v = self.function(name, &args)?;
            return v.is_finite().then_some(v);
        }
        let mut end = 0;
        let mut previous = 0;
        for b in self.rest.bytes() {
            if b.is_ascii_digit()
                || matches!(b, b'.' | b'e' | b'E')
                || (matches!(b, b'+' | b'-') && matches!(previous, b'e' | b'E'))
            {
                previous = b;
                end += 1;
            } else {
                break;
            }
        }
        let n = self.rest[..end].parse::<f64>().ok()?;
        self.rest = &self.rest[end..];
        n.is_finite().then_some(n)
    }
    fn function(&self, name: &str, args: &[f64]) -> Option<f64> {
        Some(match (name, args) {
            ("abs", [x]) => x.abs(),
            ("pow", [x, y]) => x.powf(*y),
            ("log", [x, y]) => y.log(*x),
            ("max", [_, ..]) => args.iter().copied().reduce(f64::max)?,
            ("min", [_, ..]) => args.iter().copied().reduce(f64::min)?,
            ("round", [x]) => (x + 0.5).floor(),
            ("floor", [x]) => x.floor(),
            ("ceil", [x]) => x.ceil(),
            ("sin", [x]) => x.sin(),
            ("cos", [x]) => x.cos(),
            ("tan", [x]) => x.tan(),
            ("asin", [x]) => x.asin(),
            ("acos", [x]) => x.acos(),
            ("atan", [x]) => x.atan(),
            ("pi", []) => std::f64::consts::PI,
            ("e", []) => std::f64::consts::E,
            (f, []) => self.clock.function(self.at, f)?,
            // Unknown and random functions are intentionally indeterminate.
            _ => return None,
        })
    }
}
