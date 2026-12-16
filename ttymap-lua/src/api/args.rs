//! Reading what Lua hands the API: spec and opts tables, where a key the
//! callee does not read is an error, and points, where a latitude off
//! the globe is one.

use mlua::{Table, Value};
use ttymap_engine::geo::LonLat;

/// Fail on the first key of `t` that is not in `known`, naming the
/// known ones, so a typo does not silently do nothing.
pub(crate) fn check_keys(t: &Table, what: &str, known: &[&str]) -> mlua::Result<()> {
    for pair in t.pairs::<Value, Value>() {
        let (key, _) = pair?;
        let ok = match &key {
            Value::String(s) => known.iter().any(|k| s.as_bytes() == k.as_bytes()),
            _ => false,
        };
        if !ok {
            return Err(unknown(what, &key, known));
        }
    }
    Ok(())
}

/// [`check_keys`] for an optional opts table.
pub(crate) fn check_opts(t: Option<&Table>, what: &str, known: &[&str]) -> mlua::Result<()> {
    t.map_or(Ok(()), |t| check_keys(t, what, known))
}

fn unknown(what: &str, key: &Value, known: &[&str]) -> mlua::Error {
    let key = match key {
        Value::String(s) => format!("{:?}", s.to_string_lossy()),
        Value::Integer(n) => format!("[{n}]"),
        Value::Number(n) => format!("[{n}]"),
        other => format!("[{}]", other.type_name()),
    };
    mlua::Error::runtime(format!(
        "{what}: unknown field {key} ({})",
        known.join(", ")
    ))
}

/// An error for a string option that names none of `known`.
pub(crate) fn unknown_value(what: &str, got: &str, known: &[&str]) -> mlua::Error {
    mlua::Error::runtime(format!(
        "{what}: unknown {got:?} (expected {})",
        known
            .iter()
            .map(|k| format!("{k:?}"))
            .collect::<Vec<_>>()
            .join(", ")
    ))
}

/// A latitude, which must lie on the globe.
pub(crate) fn lat(what: &str, lat: f64) -> mlua::Result<f64> {
    if (-90.0..=90.0).contains(&lat) {
        Ok(lat)
    } else {
        Err(mlua::Error::runtime(format!(
            "{what}: lat must be within -90..90, got {lat}"
        )))
    }
}

/// A point given as `lon, lat` arguments: both finite, the latitude on
/// the globe. Most swapped pairs land outside it.
pub(crate) fn point(what: &str, lon: f64, lat: f64) -> mlua::Result<LonLat> {
    if !lon.is_finite() || !lat.is_finite() {
        return Err(mlua::Error::runtime(format!(
            "{what}: lon and lat must be finite"
        )));
    }
    if !(-90.0..=90.0).contains(&lat) {
        return Err(mlua::Error::runtime(format!(
            "{what}: lat must be within -90..90, got {lat} (lon comes first)"
        )));
    }
    Ok(LonLat { lon, lat })
}

#[cfg(test)]
mod tests {
    use super::*;
    use mlua::Lua;

    #[test]
    fn an_unknown_key_names_the_known_ones() {
        let lua = Lua::new();
        let t: Table = lua.load("{ label = 'x', hint = 'H' }").eval().unwrap();
        let err = check_keys(&t, "f", &["label", "invoke"]).unwrap_err();
        assert!(
            err.to_string()
                .contains(r#"f: unknown field "hint" (label, invoke)"#),
            "{err}"
        );
        let t: Table = lua.load("{ 1 }").eval().unwrap();
        let err = check_keys(&t, "f", &["label"]).unwrap_err();
        assert!(err.to_string().contains("unknown field [1]"), "{err}");
        let t: Table = lua.load("{ label = 'x' }").eval().unwrap();
        check_keys(&t, "f", &["label", "invoke"]).unwrap();
    }

    #[test]
    fn a_point_needs_a_latitude_on_the_globe() {
        assert!(point("p", 139.7, 35.6).is_ok());
        assert!(point("p", 200.0, 35.6).is_ok());
        let err = point("p", 35.6, 139.7).unwrap_err().to_string();
        assert!(
            err.contains("lat must be within -90..90, got 139.7"),
            "{err}"
        );
        assert!(point("p", f64::NAN, 0.0).is_err());
        assert!(lat("set_camera", 200.0).is_err());
        assert!(lat("set_camera", -90.0).is_ok());
    }
}
