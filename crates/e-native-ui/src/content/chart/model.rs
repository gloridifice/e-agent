use serde_json::{Map, Value};
use std::collections::HashSet;
use yummy_gpui::kit::SharedString;

type Object = Map<String, Value>;

pub(super) enum Kind {
    Bar,
    Line,
    Area,
    Pie,
}

#[derive(Clone)]
pub(super) struct Point {
    pub label: SharedString,
    pub value: f64,
    pub index: usize,
}

pub(in crate::content) struct Chart {
    pub(super) kind: Kind,
    pub(super) title: Option<SharedString>,
    pub(super) axes: [Option<SharedString>; 2],
    pub(super) points: Vec<Point>,
}

fn object<'a>(v: &'a Value, allowed: &[&str]) -> Option<&'a Object> {
    let obj = v.as_object()?;
    obj.keys()
        .all(|k| allowed.contains(&k.as_str()))
        .then_some(obj)
}

fn text(s: &str) -> Option<&str> {
    (!s.trim().is_empty() && !s.chars().any(char::is_control) && s.chars().count() <= 256)
        .then_some(s)
}

fn field(v: &Value, numeric: bool) -> Option<(&str, Option<SharedString>)> {
    let f = object(v, &["field", "type", "title", "axis", "legend"])?;
    if let Some(t) = f.get("type") {
        match (numeric, t.as_str()?) {
            (true, "quantitative") | (false, "nominal" | "ordinal") => (),
            _ => return None,
        }
    }
    let title = f
        .get("axis")
        .and_then(|a| a.get("title"))
        .or_else(|| f.get("title"));
    Some((
        text(f.get("field")?.as_str()?)?,
        title.and_then(Value::as_str).and_then(text).map(Into::into),
    ))
}

fn bounded_depth(body: &str) -> bool {
    let (mut depth, mut quoted, mut escaped) = (0usize, false, false);
    for b in body.bytes() {
        match b {
            _ if escaped => escaped = false,
            b'\\' if quoted => escaped = true,
            b'"' => quoted = !quoted,
            _ if quoted => (),
            b'[' | b'{' => {
                depth += 1;
                if depth > 16 {
                    return false;
                }
            }
            b']' | b'}' => depth = depth.saturating_sub(1),
            _ => (),
        }
    }
    true
}

pub(in crate::content) fn parse(raw: &str, body: &str) -> Option<Chart> {
    let opening = raw.lines().next()?.trim_start();
    let fence = opening.chars().next()?;
    let count = opening.chars().take_while(|c| *c == fence).count();
    let end = raw.lines().next_back()?.trim();
    if !matches!(fence, '`' | '~')
        || count < 3
        || end.len() < count
        || !end.chars().all(|c| c == fence)
        || body.len() > 128 * 1024
        || !bounded_depth(body)
    {
        return None;
    }
    let json: Value = serde_json::from_str(body).ok()?;
    let spec = object(
        &json,
        &[
            "$schema",
            "title",
            "description",
            "width",
            "height",
            "background",
            "config",
            "padding",
            "autosize",
            "mark",
            "encoding",
            "data",
            "tooltip",
        ],
    )?;
    let mark = spec.get("mark")?;
    let name = match mark.as_str() {
        Some(name) => name,
        None => object(
            mark,
            &[
                "type",
                "tooltip",
                "color",
                "fill",
                "stroke",
                "opacity",
                "point",
                "filled",
                "cornerRadius",
                "strokeWidth",
            ],
        )?
        .get("type")?
        .as_str()?,
    };
    let (kind, min, max) = match name {
        "bar" => (Kind::Bar, 1, 64),
        "line" => (Kind::Line, 2, 512),
        "area" => (Kind::Area, 2, 512),
        "arc" => (Kind::Pie, 1, 24),
        _ => return None,
    };
    let pie = matches!(kind, Kind::Pie);
    let (x, y) = if pie { ("color", "theta") } else { ("x", "y") };
    let encoding = object(spec.get("encoding")?, &[x, y, "tooltip"])?;
    let (label, xt) = field(encoding.get(x)?, false)?;
    let (value, yt) = field(encoding.get(y)?, true)?;
    let rows = object(spec.get("data")?, &["values"])?
        .get("values")?
        .as_array()?;
    if !(min..=max).contains(&rows.len()) {
        return None;
    }
    let mut seen = HashSet::new();
    let mut points = Vec::with_capacity(rows.len());
    let mut total = 0f32;
    for (index, row) in rows.iter().enumerate() {
        let row = row.as_object()?;
        if row.len() > 32 {
            return None;
        }
        let label: SharedString = match row.get(label)? {
            Value::String(s) => text(s)?.to_owned().into(),
            Value::Number(n) => n.to_string().into(),
            _ => return None,
        };
        if !seen.insert(label.clone()) {
            return None;
        }
        let value = match row.get(value)? {
            Value::Number(n) => n.as_f64()?,
            Value::String(s) => s.trim().parse::<f64>().ok()?,
            _ => return None,
        };
        let small = value as f32;
        if !small.is_finite()
            || (value != 0. && small == 0.)
            || (matches!(kind, Kind::Pie | Kind::Area) && value < 0.)
        {
            return None;
        }
        total += small;
        points.push(Point {
            label,
            value,
            index,
        });
    }
    if pie && (!total.is_finite() || total <= 0.) {
        return None;
    }
    let title = spec
        .get("title")
        .and_then(Value::as_str)
        .and_then(text)
        .map(Into::into);
    Some(Chart {
        kind,
        title,
        axes: [xt, yt],
        points,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn pie_requires_unique_categories_and_a_positive_finite_total() {
        let chart = |rows: Value| {
            let spec = json!({
                "mark":"arc", "data":{"values":rows},
                "encoding":{"color":{"field":"k"}, "theta":{"field":"v"}}
            });
            parse("~~~echart\n{}\n~~~", &spec.to_string())
        };
        let pie = chart(json!([{"k":"A","v":1},{"k":"B","v":0}])).unwrap();
        assert_eq!(pie.points[1].label.as_str(), "B");
        for rows in [
            json!([{"k":"A","v":0}]),
            json!([{"k":"A","v":2},{"k":"B","v":-1}]),
            json!([{"k":"A","v":1},{"k":"A","v":2}]),
            json!([{"k":"A","v":2e38},{"k":"B","v":2e38}]),
        ] {
            assert!(chart(rows).is_none());
        }
    }

    #[test]
    fn incomplete_or_semantically_unsupported_charts_stay_code() {
        let mut spec = json!({
            "mark":{"type":"bar","tooltip":true}, "width":400,
            "data":{"values":[{"k":"甲","v":"1.5"}]},
            "encoding":{"x":{"field":"k"},"y":{"field":"v"}}
        });
        let chart = |s: &Value| parse("```echart\n{}\n```", &s.to_string());
        assert_eq!(chart(&spec).unwrap().points[0].value, 1.5);
        assert!(parse("```echart\n{}", &spec.to_string()).is_none());
        for bad in [json!(null), json!("NaN"), json!("20%"), json!("1e100")] {
            spec["data"]["values"][0]["v"] = bad;
            assert!(chart(&spec).is_none());
        }
        spec["data"]["values"][0]["v"] = json!(0);
        assert!(chart(&spec).is_some());
        spec["encoding"]["y"]["aggregate"] = json!("sum");
        assert!(chart(&spec).is_none());
    }
}
