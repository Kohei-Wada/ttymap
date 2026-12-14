//! The objects Lua placed with `ttymap.map:add_model`, kept here so the
//! App sends the engine only what changed since its last draw, and all
//! of them again when the engine restarts or the theme changes.

use std::collections::BTreeMap;
use std::sync::Arc;

use ttymap_engine::map::render::objects::{Model, ObjectOp, Pose};
use ttymap_tui::theme::UiTheme;

/// A color as Lua gave it: an xterm-256 index, or a name resolved
/// against the theme when sent.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum ObjectColor {
    Index(u8),
    Name(String),
}

#[derive(Debug, Clone)]
struct Stored {
    pose: Pose,
    segments: Arc<[[f32; 6]]>,
    scale: f32,
    color: ObjectColor,
}

/// What is unsent about an object.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Unsent {
    Put,
    Pose,
    Remove,
}

#[derive(Debug, Default)]
pub struct Objects {
    next_id: u32,
    stored: BTreeMap<u32, Stored>,
    unsent: BTreeMap<u32, Unsent>,
    /// Send every object again, after dropping what the engine has.
    resend: bool,
}

impl Objects {
    pub(crate) fn add(
        &mut self,
        pose: Pose,
        segments: Arc<[[f32; 6]]>,
        scale: f32,
        color: ObjectColor,
    ) -> u32 {
        self.next_id += 1;
        let id = self.next_id;
        self.stored.insert(
            id,
            Stored {
                pose,
                segments,
                scale,
                color,
            },
        );
        self.unsent.insert(id, Unsent::Put);
        id
    }

    pub(crate) fn pose(&self, id: u32) -> Option<Pose> {
        self.stored.get(&id).map(|s| s.pose)
    }

    /// Move a live object; false once it is removed.
    pub(crate) fn set_pose(&mut self, id: u32, pose: Pose) -> bool {
        let Some(s) = self.stored.get_mut(&id) else {
            return false;
        };
        s.pose = pose;
        self.unsent.entry(id).or_insert(Unsent::Pose);
        true
    }

    pub(crate) fn remove(&mut self, id: u32) {
        if self.stored.remove(&id).is_none() {
            return;
        }
        if self.unsent.insert(id, Unsent::Remove) == Some(Unsent::Put) {
            self.unsent.remove(&id);
        }
    }

    /// Send every object again with the next draw.
    pub fn resend(&mut self) {
        self.resend = true;
    }

    pub fn has_unsent(&self) -> bool {
        self.resend || !self.unsent.is_empty()
    }

    /// The changes since the last call, colors resolved in `theme`.
    pub fn take_ops(&mut self, theme: &UiTheme) -> Vec<ObjectOp> {
        let model = |s: &Stored| Model {
            pose: s.pose,
            segments: s.segments.clone(),
            scale: s.scale,
            color: match &s.color {
                ObjectColor::Index(i) => *i,
                ObjectColor::Name(n) => crate::map_api::named_xterm(theme, n)
                    .unwrap_or_else(|| crate::map_api::named_xterm(theme, "accent").unwrap_or(7)),
            },
        };
        let unsent = std::mem::take(&mut self.unsent);
        if std::mem::take(&mut self.resend) {
            return std::iter::once(ObjectOp::Clear)
                .chain(self.stored.iter().map(|(&id, s)| ObjectOp::Put {
                    id,
                    model: model(s),
                }))
                .collect();
        }
        unsent
            .into_iter()
            .map(|(id, u)| match u {
                Unsent::Remove => ObjectOp::Remove { id },
                Unsent::Put => ObjectOp::Put {
                    id,
                    model: model(&self.stored[&id]),
                },
                Unsent::Pose => ObjectOp::Pose {
                    id,
                    pose: self.stored[&id].pose,
                },
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ttymap_engine::geo::LonLat;

    fn pose(lon: f64) -> Pose {
        Pose {
            at: LonLat { lon, lat: 0.0 },
            alt: 0.0,
            sea: false,
            heading: 0.0,
            pitch: 0.0,
            roll: 0.0,
        }
    }

    fn add(objects: &mut Objects, lon: f64) -> u32 {
        objects.add(pose(lon), Arc::from([[0.0; 6]]), 1.0, ObjectColor::Index(3))
    }

    fn kinds(ops: &[ObjectOp]) -> Vec<String> {
        ops.iter()
            .map(|op| match op {
                ObjectOp::Clear => "clear".to_string(),
                ObjectOp::Put { id, model } => format!("put {id} {}", model.pose.at.lon),
                ObjectOp::Pose { id, pose } => format!("pose {id} {}", pose.at.lon),
                ObjectOp::Remove { id } => format!("remove {id}"),
            })
            .collect()
    }

    #[test]
    fn sends_each_change_once_and_only_the_latest_pose() {
        let theme = UiTheme::from_palette(&ttymap_engine::theme::DARK);
        let mut objects = Objects::default();
        let a = add(&mut objects, 1.0);
        let b = add(&mut objects, 2.0);
        objects.set_pose(a, pose(1.5));
        assert_eq!(
            kinds(&objects.take_ops(&theme)),
            ["put 1 1.5", "put 2 2"],
            "a pose before the first send rides the put"
        );
        assert!(!objects.has_unsent());
        assert!(objects.take_ops(&theme).is_empty());

        objects.set_pose(b, pose(3.0));
        objects.set_pose(b, pose(4.0));
        objects.remove(a);
        assert!(objects.has_unsent());
        assert_eq!(kinds(&objects.take_ops(&theme)), ["remove 1", "pose 2 4"]);
        assert!(
            !objects.set_pose(a, pose(9.0)),
            "a removed object stays removed"
        );
        objects.remove(a);
        assert!(!objects.has_unsent());
    }

    #[test]
    fn an_object_removed_before_it_was_sent_sends_nothing() {
        let mut objects = Objects::default();
        let a = add(&mut objects, 1.0);
        objects.remove(a);
        assert!(!objects.has_unsent());
    }

    #[test]
    fn resend_drops_and_sends_every_object() {
        let theme = UiTheme::from_palette(&ttymap_engine::theme::DARK);
        let mut objects = Objects::default();
        add(&mut objects, 1.0);
        add(&mut objects, 2.0);
        objects.take_ops(&theme);
        objects.resend();
        assert_eq!(
            kinds(&objects.take_ops(&theme)),
            ["clear", "put 1 1", "put 2 2"]
        );
    }

    #[test]
    fn names_resolve_in_the_theme_they_are_sent_in() {
        let mut objects = Objects::default();
        objects.add(
            pose(0.0),
            Arc::from([[0.0; 6]]),
            1.0,
            ObjectColor::Name("water".into()),
        );
        let color = |theme: &UiTheme, objects: &mut Objects| match &objects.take_ops(theme)[..] {
            [.., ObjectOp::Put { model, .. }] => model.color,
            ops => panic!("{ops:?}"),
        };
        let dark = UiTheme::from_palette(&ttymap_engine::theme::DARK);
        let bright = UiTheme::from_palette(&ttymap_engine::theme::BRIGHT);
        assert_eq!(color(&dark, &mut objects), ttymap_engine::theme::DARK.water);
        objects.resend();
        assert_eq!(
            color(&bright, &mut objects),
            ttymap_engine::theme::BRIGHT.water
        );
    }
}
