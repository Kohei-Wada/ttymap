//! The objects half of `ttymap.map`: models (`add_model`) and marks
//! (`add_marks`), their readers and their handles.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use mlua::{Lua, Table, UserData};

use super::charge_object;
use crate::api::args;
use crate::api::draw::hex_color;
use crate::objects::{ObjectColor, Objects};
use crate::plugin_stats::PluginStats;
use ttymap_engine::geo::LonLat;
use ttymap_engine::map::render::objects::{Model, Object, ObjectOp, Pose};
use ttymap_engine::map::render::overlay::UserMark;
use ttymap_engine::theme::{Color, Indexed};

// ── models (`ttymap.map.add_model`) ──────────────────────────────────

const POSE_FIELDS: &str = "lon, lat, alt, sea, heading, pitch, roll";

fn finite(what: &str, key: &str, value: &mlua::Value) -> mlua::Result<f64> {
    let n = match value {
        mlua::Value::Integer(i) => *i as f64,
        mlua::Value::Number(n) => *n,
        other => {
            return Err(mlua::Error::runtime(format!(
                "{what}: {key} must be a number, got {}",
                other.type_name()
            )));
        }
    };
    if n.is_finite() {
        Ok(n)
    } else {
        Err(mlua::Error::runtime(format!(
            "{what}: {key} must be finite"
        )))
    }
}

/// Set one pose field; false when `key` is not one.
fn pose_field(pose: &mut Pose, what: &str, key: &str, value: &mlua::Value) -> mlua::Result<bool> {
    let number = || finite(what, key, value);
    match key {
        "lon" => pose.at.lon = number()?,
        "lat" => pose.at.lat = args::lat(what, number()?)?,
        "alt" => pose.alt = number()?,
        "heading" => pose.heading = number()? as f32,
        "pitch" => pose.pitch = number()? as f32,
        "roll" => pose.roll = number()? as f32,
        "sea" => {
            pose.sea = match value {
                mlua::Value::Boolean(b) => *b,
                other => {
                    return Err(mlua::Error::runtime(format!(
                        "{what}: sea must be a boolean, got {}",
                        other.type_name()
                    )));
                }
            }
        }
        _ => return Ok(false),
    }
    Ok(true)
}

pub(super) fn new_model(lua: &Lua, t: &Table) -> mlua::Result<Model<ObjectColor>> {
    const WHAT: &str = "add_model";
    let mut pose = Pose {
        at: LonLat { lon: 0.0, lat: 0.0 },
        alt: 0.0,
        sea: false,
        heading: 0.0,
        pitch: 0.0,
        roll: 0.0,
    };
    let (mut lon, mut lat) = (false, false);
    let mut segments = None;
    let mut faces: Arc<[Vec<[f32; 3]>]> = Arc::from([]);
    let mut face_colors = Vec::new();
    let mut scale = 1.0;
    let mut unlit = false;
    let mut shadow = false;
    let mut color = ObjectColor::Name("accent".into());
    for pair in t.pairs::<String, mlua::Value>() {
        let (key, value) = pair?;
        lon |= key == "lon";
        lat |= key == "lat";
        if pose_field(&mut pose, WHAT, &key, &value)? {
            continue;
        }
        match key.as_str() {
            "segments" => segments = Some(model_segments(&value)?),
            "faces" => faces = model_faces(&value)?,
            "face_colors" => face_colors = model_face_colors(lua, &value)?,
            "scale" => {
                scale = finite(WHAT, &key, &value)? as f32;
                if scale <= 0.0 {
                    return Err(mlua::Error::runtime("add_model: scale must be positive"));
                }
            }
            "color" => color = object_color(lua, WHAT, &value, &dark_theme())?,
            "unlit" => {
                unlit = value
                    .as_boolean()
                    .ok_or_else(|| mlua::Error::runtime("add_model: unlit must be a boolean"))?
            }
            "shadow" => {
                shadow = value
                    .as_boolean()
                    .ok_or_else(|| mlua::Error::runtime("add_model: shadow must be a boolean"))?
            }
            _ => {
                return Err(mlua::Error::runtime(format!(
                    "add_model: unknown field {key:?} (segments, faces, face_colors, unlit, shadow, scale, color, {POSE_FIELDS})"
                )));
            }
        }
    }
    if !(lon && lat) {
        return Err(mlua::Error::runtime("add_model: lon and lat are required"));
    }
    let segments =
        segments.ok_or_else(|| mlua::Error::runtime("add_model: segments are required"))?;
    // Each face's color up to the last one given, the model's where
    // none is.
    let mut colors = Vec::new();
    for (n, face_color) in face_colors {
        if n > faces.len() {
            return Err(mlua::Error::runtime(format!(
                "add_model: face_colors names face {n} of {}",
                faces.len()
            )));
        }
        if colors.len() < n {
            colors.resize(n, color.clone());
        }
        colors[n - 1] = face_color;
    }
    Ok(Model {
        pose,
        segments,
        faces,
        face_colors: colors.into(),
        unlit,
        shadow,
        scale,
        color,
    })
}

/// `{ color, ... }` by face number, holes allowed: each with the number
/// of its face.
fn model_face_colors(lua: &Lua, value: &mlua::Value) -> mlua::Result<Vec<(usize, ObjectColor)>> {
    const WANT: &str = "add_model: face_colors must be a list of colors, one for each of faces";
    let mlua::Value::Table(t) = value else {
        return Err(mlua::Error::runtime(WANT));
    };
    let dark = dark_theme();
    let mut out = Vec::with_capacity(t.raw_len());
    for pair in t.pairs::<mlua::Value, mlua::Value>() {
        let (key, value) = pair?;
        let n = match key {
            mlua::Value::Integer(n) if n >= 1 => n as usize,
            _ => return Err(mlua::Error::runtime(WANT)),
        };
        out.push((n, object_color(lua, "add_model", &value, &dark)?));
    }
    Ok(out)
}

/// `{ {x1, y1, z1, x2, y2, z2, x3, y3, z3, ...}, ... }`: three corners
/// or more each.
fn model_faces(value: &mlua::Value) -> mlua::Result<Arc<[Vec<[f32; 3]>]>> {
    const WANT: &str =
        "add_model: faces must be a list of {x1, y1, z1, x2, y2, z2, x3, y3, z3, ...}";
    let mlua::Value::Table(t) = value else {
        return Err(mlua::Error::runtime(WANT));
    };
    let mut out = Vec::with_capacity(t.raw_len());
    for (n, f) in t.sequence_values::<mlua::Table>().enumerate() {
        let f = f.map_err(|_| mlua::Error::runtime(WANT))?;
        let len = f.raw_len();
        if len < 9 || len % 3 != 0 {
            return Err(mlua::Error::runtime(format!(
                "add_model: face {} needs three corners or more, x y z each",
                n + 1
            )));
        }
        let mut corners = Vec::with_capacity(len / 3);
        for c in 0..len / 3 {
            let mut v = [0.0f32; 3];
            for (k, slot) in v.iter_mut().enumerate() {
                *slot = finite(
                    "add_model",
                    &format!("face {} value {}", n + 1, c * 3 + k + 1),
                    &f.raw_get(c * 3 + k + 1)?,
                )? as f32;
            }
            corners.push(v);
        }
        out.push(corners);
    }
    Ok(out.into())
}

/// `{ {x1, y1, z1, x2, y2, z2}, ... }`.
fn model_segments(value: &mlua::Value) -> mlua::Result<Arc<[[f32; 6]]>> {
    let mlua::Value::Table(t) = value else {
        return Err(mlua::Error::runtime(
            "add_model: segments must be a list of {x1, y1, z1, x2, y2, z2}",
        ));
    };
    let mut out = Vec::with_capacity(t.raw_len());
    for (n, s) in t.sequence_values::<mlua::Table>().enumerate() {
        let s = s.map_err(|_| {
            mlua::Error::runtime(format!("add_model: segment {} is not a table", n + 1))
        })?;
        let mut v = [0.0f32; 6];
        for (k, slot) in v.iter_mut().enumerate() {
            *slot = finite(
                "add_model",
                &format!("segment {} value {}", n + 1, k + 1),
                &s.raw_get(k + 1)?,
            )? as f32;
        }
        out.push(v);
    }
    Ok(out.into())
}

fn dark_theme() -> ttymap_tui::theme::UiTheme {
    ttymap_tui::theme::UiTheme::from_palette(&ttymap_engine::theme::DARK)
}

/// An xterm-256 index, `"#rrggbb"`, or a name `point` and `polyline`
/// take; `dark` tells the names.
fn object_color(
    lua: &Lua,
    what: &str,
    value: &mlua::Value,
    dark: &ttymap_tui::theme::UiTheme,
) -> mlua::Result<ObjectColor> {
    match value {
        mlua::Value::Integer(n) => Ok(ObjectColor::Value(Indexed((*n).clamp(0, 255) as u8))),
        mlua::Value::String(s) => {
            let name = s.to_str()?;
            if let Some(color) = hex_color(lua, what, &name)? {
                Ok(ObjectColor::Value(color))
            } else if dark.named_color(&name).is_some() {
                Ok(ObjectColor::Name(name.as_ref().into()))
            } else {
                Err(crate::bridge::card_parse::unknown_color(what, &name))
            }
        }
        other => Err(mlua::Error::runtime(format!(
            "{what}: color must be a name or an xterm-256 index, got {}",
            other.type_name()
        ))),
    }
}

// ── marks (`ttymap.map.add_marks`) ───────────────────────────────────

/// `{ { lon =, lat =, glyph =, label =, color =, alt =, sea = }, ... }`: a mark
/// for each glyph, then each label beside it, colors left 0 and given
/// apart.
pub(super) fn new_marks(
    lua: &Lua,
    what: &str,
    t: &Table,
) -> mlua::Result<(Arc<[UserMark]>, Vec<ObjectColor>)> {
    let mut dark = None;
    let mut names: Vec<(mlua::LuaString, ObjectColor)> = Vec::new();
    let mut marks = Vec::with_capacity(t.raw_len());
    let mut colors = Vec::with_capacity(t.raw_len());
    for (n, item) in t.sequence_values::<mlua::Value>().enumerate() {
        let n = n + 1;
        let mlua::Value::Table(item) = item? else {
            return Err(mlua::Error::runtime(format!(
                "{what}: mark {n} is not a table"
            )));
        };
        let (mut lon, mut lat, mut alt, mut sea) = (None, None, 0.0, false);
        let (mut glyph, mut label) = (None, None);
        let mut color = ObjectColor::Name("accent".into());
        for pair in item.pairs::<mlua::LuaString, mlua::Value>() {
            let (key, value) = pair?;
            let text = |value: &mlua::Value| match value {
                mlua::Value::String(s) => Ok(s.to_str()?.to_string()),
                other => Err(mlua::Error::runtime(format!(
                    "{what}: mark {n} {} must be a string, got {}",
                    key.to_string_lossy(),
                    other.type_name()
                ))),
            };
            match &*key.as_bytes() {
                b"lon" => lon = Some(finite(what, &format!("mark {n} lon"), &value)?),
                b"lat" => {
                    let v = finite(what, &format!("mark {n} lat"), &value)?;
                    lat = Some(args::lat(&format!("{what}: mark {n}"), v)?)
                }
                b"alt" => alt = finite(what, &format!("mark {n} alt"), &value)? as f32,
                b"sea" => {
                    sea = match value {
                        mlua::Value::Boolean(b) => b,
                        other => {
                            return Err(mlua::Error::runtime(format!(
                                "{what}: mark {n} sea must be a boolean, got {}",
                                other.type_name()
                            )));
                        }
                    }
                }
                b"glyph" => glyph = Some(text(&value)?.chars().next().unwrap_or(' ')),
                b"label" => label = Some(text(&value)?),
                b"color" => {
                    color = match &value {
                        mlua::Value::String(s) => {
                            match names.iter().find(|(k, _)| k.as_bytes() == s.as_bytes()) {
                                Some((_, c)) => c.clone(),
                                None => {
                                    let dark = dark.get_or_insert_with(dark_theme);
                                    let c = object_color(lua, what, &value, dark)?;
                                    names.push((s.clone(), c.clone()));
                                    c
                                }
                            }
                        }
                        _ => object_color(lua, what, &value, dark.get_or_insert_with(dark_theme))?,
                    }
                }
                _ => {
                    return Err(mlua::Error::runtime(format!(
                        "{what}: unknown field {:?} in mark {n} (lon, lat, glyph, label, color, alt, sea)",
                        key.to_string_lossy()
                    )));
                }
            }
        }
        let (Some(lon), Some(lat)) = (lon, lat) else {
            return Err(mlua::Error::runtime(format!(
                "{what}: mark {n} needs lon and lat"
            )));
        };
        if glyph.is_none() && label.is_none() {
            return Err(mlua::Error::runtime(format!(
                "{what}: mark {n} needs a glyph or a label"
            )));
        }
        let at = LonLat { lon, lat };
        let texts = glyph
            .map(|g| (g.to_string(), 0))
            .into_iter()
            .chain(label.map(|l| (l, 1)));
        for (text, skip) in texts {
            marks.push(UserMark {
                at,
                alt,
                sea,
                text,
                color: Color::NONE,
                skip,
            });
            colors.push(color.clone());
        }
    }
    Ok((marks.into(), colors))
}

/// What `ttymap.map.add_marks` returns.
pub(super) struct MarksHandle {
    pub(super) id: u32,
    pub(super) objects: Rc<RefCell<Objects>>,
    pub(super) plugins: Rc<PluginStats>,
}

impl UserData for MarksHandle {
    fn add_methods<M: mlua::UserDataMethods<Self>>(methods: &mut M) {
        // `handle:set{ { lon =, lat =, ... }, ... }` — the marks drawn
        // from now on. Nothing once removed.
        methods.add_method("set", |lua, this, t: Table| {
            let (marks, colors) = new_marks(lua, "set", &t)?;
            if this
                .objects
                .borrow_mut()
                .set_marks(this.id, marks.clone(), colors)
            {
                let (id, object) = (this.id, Object::Marks(marks));
                charge_object(&this.plugins, lua, &ObjectOp::Put { id, object });
            }
            Ok(())
        });

        methods.add_method("remove", |_, this, ()| {
            this.objects.borrow_mut().remove(this.id);
            Ok(())
        });
    }
}

/// What `ttymap.map.add_model` returns.
pub(super) struct ModelHandle {
    pub(super) id: u32,
    pub(super) objects: Rc<RefCell<Objects>>,
    pub(super) plugins: Rc<PluginStats>,
}

impl UserData for ModelHandle {
    fn add_methods<M: mlua::UserDataMethods<Self>>(methods: &mut M) {
        // `handle:set{ lon =, lat =, alt =, sea =, heading =, pitch =, roll = }`
        // — omitted fields keep their value. Nothing once removed.
        methods.add_method("set", |lua, this, t: Table| {
            let Some(mut pose) = this.objects.borrow().pose(this.id) else {
                return Ok(());
            };
            for pair in t.pairs::<String, mlua::Value>() {
                let (key, value) = pair?;
                if !pose_field(&mut pose, "set", &key, &value)? {
                    return Err(mlua::Error::runtime(format!(
                        "set: unknown field {key:?} ({POSE_FIELDS})"
                    )));
                }
            }
            this.objects.borrow_mut().set_pose(this.id, pose);
            charge_object(&this.plugins, lua, &ObjectOp::Move { id: this.id, pose });
            Ok(())
        });

        methods.add_method("remove", |_, this, ()| {
            this.objects.borrow_mut().remove(this.id);
            Ok(())
        });
    }
}
