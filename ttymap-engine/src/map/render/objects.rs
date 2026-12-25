//! Objects Lua placed in the world once, kept by the engine and drawn
//! in every 3D frame until removed: models, and sets of points and
//! labels. The App sends only what changed, as [`ObjectOp`]s before the
//! `Draw` that should show it.

use crate::theme::Color;
use std::collections::BTreeMap;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::geo::LonLat;
use crate::map::render::overlay::UserMark;

/// Where an object stands and which way it faces.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Pose {
    pub at: LonLat,
    /// Metres above the ground, or above the sea with `sea`.
    pub alt: f64,
    pub sea: bool,
    /// Degrees: heading clockwise from north, pitch nose up, roll right
    /// wing down.
    pub heading: f32,
    pub pitch: f32,
    pub roll: f32,
}

/// A wireframe of 3D line segments placed in the world. The engine
/// draws it in [`Color`]; Lua keeps it in colors it resolves per theme.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Model<C = Color> {
    pub pose: Pose,
    /// Segments in the model's own frame (x right, y ahead, z up), each
    /// `[x1, y1, z1, x2, y2, z2]`, in metres once times `scale`.
    pub segments: Arc<[[f32; 6]]>,
    /// Flat polygons in the same frame, each its corners in order: they
    /// hide what is behind them, this model's own far lines included.
    pub faces: Arc<[Vec<[f32; 3]>]>,
    /// The faces' colors in their order; a face past its end is filled
    /// in `color`.
    pub face_colors: Arc<[C]>,
    /// Faces filled in their own color as it is, not shaded by the light.
    #[serde(default)]
    pub unlit: bool,
    /// Whether it darkens the ground straight below it.
    #[serde(default)]
    pub shadow: bool,
    pub scale: f32,
    pub color: C,
}

impl<C> Model<C> {
    /// The same model with each color turned by `f`.
    pub fn map_colors<D>(&self, mut f: impl FnMut(&C) -> D) -> Model<D> {
        Model {
            pose: self.pose,
            segments: self.segments.clone(),
            faces: self.faces.clone(),
            face_colors: self.face_colors.iter().map(&mut f).collect(),
            unlit: self.unlit,
            shadow: self.shadow,
            scale: self.scale,
            color: f(&self.color),
        }
    }
}

/// What can be placed in the world.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Object {
    Model(Model),
    /// A set of points and labels.
    Marks(Arc<[UserMark]>),
}

/// One change to the objects.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ObjectOp {
    /// Add an object, or replace the one with this id.
    Put {
        id: u32,
        object: Object,
    },
    /// Move a model.
    Move {
        id: u32,
        pose: Pose,
    },
    Remove {
        id: u32,
    },
}

/// The objects the 3D view draws, by id.
#[derive(Debug, Default)]
pub struct Objects {
    models: BTreeMap<u32, Model>,
    marks: BTreeMap<u32, Arc<[UserMark]>>,
}

impl Objects {
    pub fn apply(&mut self, ops: impl IntoIterator<Item = ObjectOp>) {
        for op in ops {
            match op {
                ObjectOp::Put {
                    id,
                    object: Object::Model(model),
                } => {
                    self.marks.remove(&id);
                    self.models.insert(id, model);
                }
                ObjectOp::Put {
                    id,
                    object: Object::Marks(marks),
                } => {
                    self.models.remove(&id);
                    self.marks.insert(id, marks);
                }
                ObjectOp::Move { id, pose } => {
                    if let Some(m) = self.models.get_mut(&id) {
                        m.pose = pose;
                    }
                }
                ObjectOp::Remove { id } => {
                    self.models.remove(&id);
                    self.marks.remove(&id);
                }
            }
        }
    }

    pub fn models(&self) -> impl ExactSizeIterator<Item = &Model> {
        self.models.values()
    }

    /// Every kept mark, set by set in the order they were added.
    pub fn marks(&self) -> impl Iterator<Item = &UserMark> {
        self.marks.values().flat_map(|m| m.iter())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::Indexed;

    fn model(lon: f64) -> Model {
        Model {
            pose: Pose {
                at: LonLat { lon, lat: 0.0 },
                alt: 0.0,
                sea: false,
                heading: 0.0,
                pitch: 0.0,
                roll: 0.0,
            },
            segments: Arc::from([[0.0, 0.0, 0.0, 1.0, 0.0, 0.0]]),
            faces: Arc::from([]),
            face_colors: Arc::from([]),
            unlit: false,
            shadow: false,
            scale: 1.0,
            color: Indexed(1),
        }
    }

    fn lons(objects: &Objects) -> Vec<f64> {
        objects.models().map(|m| m.pose.at.lon).collect()
    }

    #[test]
    fn put_move_and_remove() {
        let mut objects = Objects::default();
        objects.apply(vec![
            ObjectOp::Put {
                id: 1,
                object: Object::Model(model(1.0)),
            },
            ObjectOp::Put {
                id: 2,
                object: Object::Model(model(2.0)),
            },
        ]);
        assert_eq!(lons(&objects), [1.0, 2.0]);

        let mut pose = model(5.0).pose;
        pose.heading = 90.0;
        objects.apply(vec![ObjectOp::Move { id: 2, pose }]);
        assert_eq!(lons(&objects), [1.0, 5.0]);
        assert_eq!(objects.models().nth(1).unwrap().pose.heading, 90.0);

        objects.apply(vec![
            ObjectOp::Move { id: 9, pose },
            ObjectOp::Remove { id: 1 },
        ]);
        assert_eq!(lons(&objects), [5.0], "moving an unknown id adds nothing");
    }

    fn marks(texts: &[&str]) -> Arc<[UserMark]> {
        texts
            .iter()
            .map(|t| UserMark {
                at: LonLat { lon: 0.0, lat: 0.0 },
                alt: 0.0,
                sea: false,
                text: (*t).to_string(),
                color: Indexed(1),
                skip: 0,
            })
            .collect()
    }

    fn texts(objects: &Objects) -> Vec<&str> {
        objects.marks().map(|m| m.text.as_str()).collect()
    }

    #[test]
    fn mark_sets_add_replace_and_remove() {
        let mut objects = Objects::default();
        objects.apply(vec![
            ObjectOp::Put {
                id: 1,
                object: Object::Marks(marks(&["a", "b"])),
            },
            ObjectOp::Put {
                id: 2,
                object: Object::Model(model(1.0)),
            },
            ObjectOp::Put {
                id: 3,
                object: Object::Marks(marks(&["c"])),
            },
        ]);
        assert_eq!(texts(&objects), ["a", "b", "c"]);

        objects.apply(vec![ObjectOp::Put {
            id: 1,
            object: Object::Marks(marks(&["d"])),
        }]);
        assert_eq!(texts(&objects), ["d", "c"], "a set is replaced whole");

        objects.apply(vec![ObjectOp::Remove { id: 3 }]);
        assert_eq!(texts(&objects), ["d"]);
        assert_eq!(objects.models().len(), 1);

        objects.apply(vec![ObjectOp::Put {
            id: 2,
            object: Object::Marks(marks(&["e"])),
        }]);
        assert_eq!(texts(&objects), ["d", "e"]);
        assert_eq!(objects.models().len(), 0, "an id holds one object");
    }
}
