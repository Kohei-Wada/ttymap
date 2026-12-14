//! Objects Lua placed in the world once, kept by the engine and drawn
//! in every 3D frame until removed. The App sends only what changed,
//! as [`ObjectOp`]s inside `RenderTask::Draw`.

use std::collections::BTreeMap;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::geo::LonLat;

/// Where an object stands and which way it faces.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Pose {
    pub at: LonLat,
    /// Metres above the ground, or above the sea with `sea`.
    pub alt: f32,
    pub sea: bool,
    /// Degrees: heading clockwise from north, pitch nose up, roll right
    /// wing down.
    pub heading: f32,
    pub pitch: f32,
    pub roll: f32,
}

/// A wireframe of 3D line segments placed in the world.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Model {
    pub pose: Pose,
    /// Segments in the model's own frame (x right, y ahead, z up), each
    /// `[x1, y1, z1, x2, y2, z2]`, in metres once times `scale`.
    pub segments: Arc<[[f32; 6]]>,
    pub scale: f32,
    pub color: u8,
}

/// One change to the objects.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ObjectOp {
    /// Drop every object.
    Clear,
    /// Add an object, or replace the one with this id.
    Put {
        id: u32,
        model: Model,
    },
    /// Move an object.
    Pose {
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
}

impl Objects {
    pub fn apply(&mut self, ops: Vec<ObjectOp>) {
        for op in ops {
            match op {
                ObjectOp::Clear => self.models.clear(),
                ObjectOp::Put { id, model } => {
                    self.models.insert(id, model);
                }
                ObjectOp::Pose { id, pose } => {
                    if let Some(m) = self.models.get_mut(&id) {
                        m.pose = pose;
                    }
                }
                ObjectOp::Remove { id } => {
                    self.models.remove(&id);
                }
            }
        }
    }

    pub fn models(&self) -> impl ExactSizeIterator<Item = &Model> {
        self.models.values()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
            scale: 1.0,
            color: 1,
        }
    }

    fn lons(objects: &Objects) -> Vec<f64> {
        objects.models().map(|m| m.pose.at.lon).collect()
    }

    #[test]
    fn put_pose_remove_and_clear() {
        let mut objects = Objects::default();
        objects.apply(vec![
            ObjectOp::Put {
                id: 1,
                model: model(1.0),
            },
            ObjectOp::Put {
                id: 2,
                model: model(2.0),
            },
        ]);
        assert_eq!(lons(&objects), [1.0, 2.0]);

        let mut pose = model(5.0).pose;
        pose.heading = 90.0;
        objects.apply(vec![ObjectOp::Pose { id: 2, pose }]);
        assert_eq!(lons(&objects), [1.0, 5.0]);
        assert_eq!(objects.models().nth(1).unwrap().pose.heading, 90.0);

        objects.apply(vec![
            ObjectOp::Pose { id: 9, pose },
            ObjectOp::Remove { id: 1 },
        ]);
        assert_eq!(lons(&objects), [5.0], "posing an unknown id adds nothing");

        objects.apply(vec![ObjectOp::Clear]);
        assert_eq!(objects.models().len(), 0);
    }
}
