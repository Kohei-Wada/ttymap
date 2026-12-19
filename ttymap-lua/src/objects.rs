//! The objects Lua placed with `ttymap.map.add_model` and
//! `ttymap.map.add_marks`, kept here so the App sends the engine only
//! what changed since its last draw, and all of them again when the
//! engine restarts or the theme changes. The flat map draws the marks
//! from here every frame.

use std::collections::BTreeMap;
use std::sync::Arc;

use ttymap_engine::map::render::objects::{Model, Object, ObjectOp, Pose};
use ttymap_engine::map::render::overlay::UserMark;
use ttymap_engine::theme::{Color, Indexed};
use ttymap_tui::theme::UiTheme;

/// A color as Lua gave it: an xterm-256 index, or a name resolved
/// against the theme when sent.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum ObjectColor {
    Value(Color),
    Name(std::rc::Rc<str>),
}

#[derive(Debug, Clone)]
struct Stored {
    pose: Pose,
    segments: Arc<[[f32; 6]]>,
    faces: Arc<[Vec<[f32; 3]>]>,
    face_colors: Arc<[ObjectColor]>,
    scale: f32,
    color: ObjectColor,
}

/// A set of marks: each mark's color 0 until resolved in a theme.
#[derive(Debug)]
struct MarkSet {
    marks: Arc<[UserMark]>,
    colors: Vec<ObjectColor>,
    /// `marks` with their colors, in the theme first asked for since
    /// they changed or [`Objects::resend`] (a theme change) dropped it.
    resolved: Option<Arc<[UserMark]>>,
}

impl MarkSet {
    fn resolved(&mut self, theme: &UiTheme) -> Arc<[UserMark]> {
        self.resolved
            .get_or_insert_with(|| {
                self.marks
                    .iter()
                    .zip(&self.colors)
                    .map(|(m, c)| UserMark {
                        color: color(c, theme),
                        ..m.clone()
                    })
                    .collect()
            })
            .clone()
    }
}

fn color(color: &ObjectColor, theme: &UiTheme) -> Color {
    match color {
        ObjectColor::Value(c) => *c,
        ObjectColor::Name(n) => theme
            .named_color(n)
            .unwrap_or_else(|| theme.named_color("accent").unwrap_or(Indexed(7))),
    }
}

/// What is unsent about an object.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Unsent {
    Put,
    Pose,
    Marks,
    Remove,
}

#[derive(Debug, Default)]
pub struct Objects {
    next_id: u32,
    stored: BTreeMap<u32, Stored>,
    mark_sets: BTreeMap<u32, MarkSet>,
    unsent: BTreeMap<u32, Unsent>,
    /// Send every object again.
    resend: bool,
}

impl Objects {
    pub(crate) fn add(
        &mut self,
        pose: Pose,
        segments: Arc<[[f32; 6]]>,
        faces: Arc<[Vec<[f32; 3]>]>,
        face_colors: Arc<[ObjectColor]>,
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
                faces,
                face_colors,
                scale,
                color,
            },
        );
        self.unsent.insert(id, Unsent::Put);
        id
    }

    /// Keep `marks`, colored by `colors`, until removed.
    pub(crate) fn add_marks(&mut self, marks: Arc<[UserMark]>, colors: Vec<ObjectColor>) -> u32 {
        self.next_id += 1;
        let id = self.next_id;
        self.mark_sets.insert(
            id,
            MarkSet {
                marks,
                colors,
                resolved: None,
            },
        );
        self.unsent.insert(id, Unsent::Put);
        id
    }

    /// Replace a live set's marks; false once it is removed.
    pub(crate) fn set_marks(
        &mut self,
        id: u32,
        marks: Arc<[UserMark]>,
        colors: Vec<ObjectColor>,
    ) -> bool {
        let Some(set) = self.mark_sets.get_mut(&id) else {
            return false;
        };
        *set = MarkSet {
            marks,
            colors,
            resolved: None,
        };
        self.unsent.entry(id).or_insert(Unsent::Marks);
        true
    }

    /// Every kept set's marks, colors resolved in `theme`.
    fn mark_sets(&mut self, theme: &UiTheme) -> Vec<Arc<[UserMark]>> {
        self.mark_sets
            .values_mut()
            .map(|s| s.resolved(theme))
            .collect()
    }

    /// Draw the marks over a flat map; the engine draws them in 3D.
    pub fn draw_flat(&mut self, map: &mut crate::MapApi<'_>) {
        if map.view3d().is_some() {
            return;
        }
        for set in self.mark_sets(map.theme()) {
            for mark in set.iter() {
                map.flat_mark(mark);
            }
        }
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
        if self.stored.remove(&id).is_none() && self.mark_sets.remove(&id).is_none() {
            return;
        }
        if self.unsent.insert(id, Unsent::Remove) == Some(Unsent::Put) {
            self.unsent.remove(&id);
        }
    }

    /// Send every object again with the next draw, marks resolved in
    /// the theme then.
    pub fn resend(&mut self) {
        self.resend = true;
        for set in self.mark_sets.values_mut() {
            set.resolved = None;
        }
    }

    pub fn has_unsent(&self) -> bool {
        self.resend || !self.unsent.is_empty()
    }

    /// The changes since the last call, colors resolved in `theme`.
    pub fn take_ops(&mut self, theme: &UiTheme) -> Vec<ObjectOp> {
        let model = |s: &Stored| Model {
            pose: s.pose,
            segments: s.segments.clone(),
            faces: s.faces.clone(),
            face_colors: s.face_colors.iter().map(|c| color(c, theme)).collect(),
            scale: s.scale,
            color: color(&s.color, theme),
        };
        let unsent = std::mem::take(&mut self.unsent);
        if std::mem::take(&mut self.resend) {
            // A Put replaces what the engine has under its id; only the
            // removals not sent yet leave anything else behind.
            let removed = unsent
                .into_iter()
                .filter(|&(_, u)| u == Unsent::Remove)
                .map(|(id, _)| ObjectOp::Remove { id });
            let models = self.stored.iter().map(|(&id, s)| ObjectOp::Put {
                id,
                object: Object::Model(model(s)),
            });
            let marks = self.mark_sets.iter_mut().map(|(&id, s)| ObjectOp::Put {
                id,
                object: Object::Marks(s.resolved(theme)),
            });
            return removed.chain(models).chain(marks).collect();
        }
        unsent
            .into_iter()
            .map(|(id, u)| match (u, self.mark_sets.get_mut(&id)) {
                (Unsent::Remove, _) => ObjectOp::Remove { id },
                (_, Some(set)) => ObjectOp::Put {
                    id,
                    object: Object::Marks(set.resolved(theme)),
                },
                (Unsent::Pose, None) => ObjectOp::Move {
                    id,
                    pose: self.stored[&id].pose,
                },
                (_, None) => ObjectOp::Put {
                    id,
                    object: Object::Model(model(&self.stored[&id])),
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
        objects.add(
            pose(lon),
            Arc::from([[0.0; 6]]),
            Arc::from([]),
            Arc::from([]),
            1.0,
            ObjectColor::Value(Indexed(3)),
        )
    }

    fn kinds(ops: &[ObjectOp]) -> Vec<String> {
        ops.iter()
            .map(|op| match op {
                ObjectOp::Put {
                    id,
                    object: Object::Model(model),
                } => format!("put {id} {}", model.pose.at.lon),
                ObjectOp::Move { id, pose } => format!("move {id} {}", pose.at.lon),
                ObjectOp::Put {
                    id,
                    object: Object::Marks(marks),
                } => format!(
                    "marks {id} {}",
                    marks
                        .iter()
                        .map(|m| format!("{}:{}", m.text, m.color.indexed()))
                        .collect::<Vec<_>>()
                        .join(",")
                ),
                ObjectOp::Remove { id } => format!("remove {id}"),
            })
            .collect()
    }

    fn marks(texts: &[&str]) -> (Arc<[UserMark]>, Vec<ObjectColor>) {
        let marks = texts
            .iter()
            .map(|t| UserMark {
                at: LonLat { lon: 0.0, lat: 0.0 },
                alt: 0.0,
                sea: false,
                text: (*t).to_string(),
                color: Indexed(0),
                skip: 0,
            })
            .collect();
        (
            marks,
            texts
                .iter()
                .map(|_| ObjectColor::Value(Indexed(5)))
                .collect(),
        )
    }

    #[test]
    fn mark_sets_send_when_added_replaced_and_removed() {
        let theme = UiTheme::from_palette(&ttymap_engine::theme::DARK);
        let mut objects = Objects::default();
        let (m, c) = marks(&["a", "b"]);
        let set = objects.add_marks(m, c);
        let (m, c) = marks(&["c"]);
        assert!(objects.set_marks(set, m, c));
        let model = add(&mut objects, 1.0);
        assert_eq!(
            kinds(&objects.take_ops(&theme)),
            ["marks 1 c:5", "put 2 1"],
            "a set replaced before the first send sends once"
        );
        assert!(!objects.has_unsent());

        let (m, c) = marks(&["d", "e"]);
        objects.set_marks(set, m, c);
        objects.set_pose(model, pose(2.0));
        assert_eq!(
            kinds(&objects.take_ops(&theme)),
            ["marks 1 d:5,e:5", "move 2 2"]
        );

        objects.remove(set);
        assert_eq!(kinds(&objects.take_ops(&theme)), ["remove 1"]);
        let (m, c) = marks(&["f"]);
        assert!(!objects.set_marks(set, m, c), "a removed set stays removed");
        assert!(!objects.has_unsent());

        let (m, c) = marks(&["g"]);
        let gone = objects.add_marks(m, c);
        objects.remove(gone);
        assert!(
            !objects.has_unsent(),
            "a set removed before it was sent sends nothing"
        );
    }

    #[test]
    fn mark_sets_resolve_names_in_the_theme_and_resend() {
        let mut objects = Objects::default();
        let (m, _) = marks(&["a", "b"]);
        objects.add_marks(
            m,
            vec![
                ObjectColor::Name("water".into()),
                ObjectColor::Value(Indexed(3)),
            ],
        );
        add(&mut objects, 1.0);
        let dark = UiTheme::from_palette(&ttymap_engine::theme::DARK);
        let bright = UiTheme::from_palette(&ttymap_engine::theme::BRIGHT);
        assert_eq!(
            kinds(&objects.take_ops(&dark)),
            [
                format!(
                    "marks 1 a:{},b:3",
                    ttymap_engine::theme::DARK.water.indexed()
                ),
                "put 2 1".to_string()
            ]
        );
        assert_eq!(
            objects.mark_sets(&dark)[0][0].color,
            ttymap_engine::theme::DARK.water
        );
        objects.resend();
        assert_eq!(
            kinds(&objects.take_ops(&bright)),
            [
                "put 2 1".to_string(),
                format!(
                    "marks 1 a:{},b:3",
                    ttymap_engine::theme::BRIGHT.water.indexed()
                ),
            ]
        );
        assert_eq!(
            objects.mark_sets(&bright)[0][0].color,
            ttymap_engine::theme::BRIGHT.water,
            "the flat map draws them in the new theme too"
        );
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
        assert_eq!(kinds(&objects.take_ops(&theme)), ["remove 1", "move 2 4"]);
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
    fn resend_sends_every_object_and_the_removals_not_sent() {
        let theme = UiTheme::from_palette(&ttymap_engine::theme::DARK);
        let mut objects = Objects::default();
        let a = add(&mut objects, 1.0);
        add(&mut objects, 2.0);
        add(&mut objects, 3.0);
        objects.take_ops(&theme);
        objects.remove(a);
        objects.resend();
        assert_eq!(
            kinds(&objects.take_ops(&theme)),
            ["remove 1", "put 2 2", "put 3 3"]
        );
    }

    #[test]
    fn names_resolve_in_the_theme_they_are_sent_in() {
        let mut objects = Objects::default();
        objects.add(
            pose(0.0),
            Arc::from([[0.0; 6]]),
            Arc::from([]),
            Arc::from([]),
            1.0,
            ObjectColor::Name("water".into()),
        );
        let color = |theme: &UiTheme, objects: &mut Objects| match &objects.take_ops(theme)[..] {
            [
                ..,
                ObjectOp::Put {
                    object: Object::Model(model),
                    ..
                },
            ] => model.color,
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
