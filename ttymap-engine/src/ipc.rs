//! What the parent and the engine child say to each other, and how it
//! crosses the pipe; the child's side of it is [`crate::worker`].
//!
//! Wire format: each message is a u32 little-endian length followed by
//! a postcard-encoded payload. Parent → child carries [`EngineCommand`];
//! child → parent carries [`EngineEvent`]. Both directions are
//! independent — the parent need not block on a reply after sending a
//! command, and the child emits frames / state events whenever the
//! engine produces them.
//!
//! See `docs/architecture.md` and #348 for the multi-process design.

use std::io::{self, Read, Write};
use std::path::PathBuf;
use std::sync::Arc;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::config::Config;
use crate::map::Viewport;
use crate::map::render::frame::MapFrame;
use crate::map::render::objects::{Object, Pose};
use crate::map::render::overlay::Overlays;
use crate::map::render::pipeline::DrawMode;
use crate::map::render::places::{KeptPlaces, SentPlaces};
use crate::map::render::view3d::{KeptBlocks, KeptGrids, SentBlocks, SentGrids};
use crate::theme::ThemeId;

/// The version of [`EngineCommand`] and [`EngineEvent`]. Raise it with
/// any change to either; an engine of another version refuses to start.
pub const PROTOCOL_VERSION: u32 = 17;

/// Where an engine keeps tiles on disk and finds the saved areas.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Folders {
    /// The parent's: the tile-cache root (e.g. `~/.cache/ttymap/`),
    /// `None` for no disk cache, and the saved areas
    /// (`~/.local/share/ttymap/areas/`), read only with a cache.
    Given {
        cache: Option<PathBuf>,
        areas: Option<PathBuf>,
    },
    /// Those of the machine the engine runs on, which the parent may
    /// not share; `cache` false keeps no tiles on disk.
    Own { cache: bool },
}

impl Default for Folders {
    fn default() -> Self {
        Self::Given {
            cache: None,
            areas: None,
        }
    }
}

/// Parent → child commands. The first message after spawn must be
/// [`EngineCommand::Init`]; everything else is either rejected with an
/// [`EngineEvent::Error`] or interpreted as a shutdown intent.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum EngineCommand {
    /// One-shot boot. Builds the tile cache + render pipeline + render
    /// thread inside the child. Reply: [`EngineEvent::Ready`].
    ///
    /// `version` is the sender's [`PROTOCOL_VERSION`]. It and this
    /// variant stay first, so an engine reads it even when the rest of
    /// the message has changed shape.
    ///
    /// `folders` says where the tiles and saved areas are; the engine
    /// itself never resolves XDG paths (#362).
    Init {
        version: u32,
        config: Config,
        folders: Folders,
        width: usize,
        height: usize,
        theme: ThemeId,
    },
    /// Terminal resize.
    Resize { width: usize, height: usize },
    /// Swap the active theme (rebuilds the styler on the render thread).
    SetTheme(ThemeId),
    /// Toggle tile-rendered text labels. Caller is responsible for
    /// the follow-up [`EngineCommand::Draw`].
    SetLabelsVisible(bool),
    /// The time the 3D view's sky is drawn for. Caller is responsible
    /// for the follow-up [`EngineCommand::Draw`].
    SetSky(crate::config::Sky),
    /// The weather the 3D view's sky shows, eased to from the one before.
    /// Caller is responsible for the follow-up [`EngineCommand::Draw`].
    SetWeather(crate::config::Weather),
    /// Show / hide one MVT source layer. Caller is responsible for
    /// the follow-up [`EngineCommand::Draw`]. Unknown layer names
    /// are accepted silently so the API stays forward-compatible
    /// with schemas added later.
    SetLayerVisible { layer: String, visible: bool },
    /// Place an object, or replace the one with this id. Like the moves
    /// and removals, shown from the next [`EngineCommand::Draw`] on.
    Put { id: u32, object: Object },
    /// Move a model placed with `Put`.
    Move { id: u32, pose: Pose },
    /// Take an object away.
    Remove { id: u32 },
    /// Render a fresh frame at the supplied viewport. `overlays` is
    /// the per-frame batch of Lua-pushed polylines drained by the
    /// App after each `ui::compose`. The App owns the camera; the engine
    /// renders exactly the viewport it is handed. `id`
    /// comes back with the frame drawn for it. `time` is the unix
    /// seconds it is drawn for: the sky's, and how long labels stay
    /// hidden; the engine reads no clock for what it draws. `clock`,
    /// when a plugin set the world's time, is the sky's in its place.
    /// `mode` says whether it waits for the tiles.
    Draw {
        id: u64,
        time: f64,
        clock: Option<f64>,
        mode: DrawMode,
        viewport: Viewport,
        overlays: Overlays,
    },
    /// Cooperative shutdown. The child exits at once, abandoning any
    /// in-flight frame. EOF on stdin is treated the same way.
    Shutdown,
}

/// Child → parent events.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum EngineEvent {
    /// Handshake reply: engine has built and is ready for commands.
    /// Carries the tile backend's attribution string so the parent
    /// doesn't need an extra round-trip to read it (the tile store builds
    /// it during `Engine::new`, IPC has no reason to lose it).
    Ready { attribution: Option<String> },
    /// A completed frame, postcard-encoded: about 115 KB flat at 240×80;
    /// a 3D frame also carries a terrain grid and a near tile's buildings
    /// (about 300 KB in Shinjuku) the first time each is in one;
    /// any frame the names of a tile about its center the first time.
    /// With the id of the latest `Draw` the engine had drawn.
    FrameReady(Box<MapFrame>, u64),
    /// Protocol or runtime error from the child. Best-effort; the
    /// child may exit immediately after emitting this.
    Error(String),
}

/// What an engine leaves out of the frames it sends: a tile's buildings,
/// grids and names cross once, and [`Fill`] puts them back.
#[derive(Default)]
pub struct Trim {
    blocks: SentBlocks,
    grids: SentGrids,
    places: SentPlaces,
}

impl Trim {
    pub fn frame(&mut self, frame: &mut MapFrame) {
        if let Some(relief) = &mut frame.relief {
            Arc::make_mut(relief).strip_sent(&mut self.blocks, &mut self.grids);
        }
        self.places.strip(&mut frame.places);
    }
}

/// What the parent was sent, to make each received event whole again.
#[derive(Default)]
pub struct Fill {
    blocks: KeptBlocks,
    grids: KeptGrids,
    places: KeptPlaces,
}

impl Fill {
    pub fn event(&mut self, event: EngineEvent) -> EngineEvent {
        match event {
            EngineEvent::FrameReady(mut frame, draw) => {
                if let Some(relief) = &mut frame.relief {
                    Arc::make_mut(relief).fill_kept(&mut self.blocks, &mut self.grids);
                }
                self.places.fill(&mut frame.places);
                EngineEvent::FrameReady(frame, draw)
            }
            other => other,
        }
    }
}

// ---------------------------------------------------------------------------
// Codec
// ---------------------------------------------------------------------------

/// Maximum payload size we accept on the wire. Sized to comfortably
/// hold a 3D `MapFrame` from a very large terminal plus headroom; rejecting anything larger guards against a buggy
/// or hostile peer flooding us with a multi-gigabyte length prefix.
const MAX_MESSAGE_BYTES: u32 = 16 * 1024 * 1024;

/// Bytes `msg` takes on the wire, without the length prefix.
pub fn encoded_len<T: Serialize + ?Sized>(msg: &T) -> usize {
    postcard::serialize_with_flavor(msg, postcard::ser_flavors::Size::default()).unwrap_or(0)
}

/// Write a length-prefixed postcard message. Caller is responsible for
/// flushing the writer when latency matters.
pub fn write_message<W: Write, T: Serialize>(w: &mut W, msg: &T) -> io::Result<()> {
    let bytes =
        postcard::to_stdvec(msg).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    let len = u32::try_from(bytes.len())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "message exceeds u32 length"))?;
    if len > MAX_MESSAGE_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "message exceeds MAX_MESSAGE_BYTES",
        ));
    }
    w.write_all(&len.to_le_bytes())?;
    w.write_all(&bytes)?;
    Ok(())
}

/// Read one length-prefixed postcard message. Returns `Err` with
/// `UnexpectedEof` kind when the peer closes the pipe — callers
/// should treat that as a graceful shutdown signal.
pub fn read_message<T: DeserializeOwned, R: Read>(r: &mut R) -> io::Result<T> {
    let buf = read_frame(r)?;
    postcard::from_bytes(&buf).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

pub(crate) fn read_frame<R: Read>(r: &mut R) -> io::Result<Vec<u8>> {
    let mut len_bytes = [0u8; 4];
    r.read_exact(&mut len_bytes)?;
    let len = u32::from_le_bytes(len_bytes);
    if len > MAX_MESSAGE_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "message exceeds MAX_MESSAGE_BYTES",
        ));
    }
    let mut buf = vec![0u8; len as usize];
    r.read_exact(&mut buf)?;
    Ok(buf)
}

/// The protocol version an `Init` frame carries, read without decoding
/// the rest. `None` when the frame is not an `Init`.
fn init_version(frame: &[u8]) -> Option<u32> {
    match postcard::take_from_bytes::<(u32, u32)>(frame) {
        Ok(((0, version), _)) => Some(version),
        _ => None,
    }
}

/// Why an engine refuses the first message, if it does.
pub(crate) fn refuse_init(frame: &[u8]) -> Option<String> {
    match init_version(frame) {
        Some(PROTOCOL_VERSION) | None => None,
        Some(v) => Some(format!(
            "engine protocol mismatch: the app speaks version {v}, this engine \
             (ttymap {}) version {PROTOCOL_VERSION}; run the same ttymap for both",
            env!("CARGO_PKG_VERSION")
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geo::LonLat;
    use crate::map::View3d;
    use crate::map::render::objects::Model;
    use crate::map::render::overlay::{UserMark, UserPolyline};
    use crate::theme::Indexed;

    /// Encode `value`, decode it back, hand the decoded value to
    /// `check`. EngineCommand / EngineEvent don't impl PartialEq
    /// transitively (Config / MapAction / MapFrame in chain), so the
    /// roundtrip assert is callsite-provided.
    fn roundtrip<T: Serialize + DeserializeOwned>(value: &T, check: impl FnOnce(T)) {
        let mut buf = Vec::new();
        write_message(&mut buf, value).expect("write");
        let mut cursor = io::Cursor::new(buf);
        let decoded: T = read_message(&mut cursor).expect("read");
        check(decoded);
    }

    #[test]
    fn command_init_round_trips() {
        let cmd = EngineCommand::Init {
            version: PROTOCOL_VERSION,
            config: Config::default(),
            folders: Folders::Given {
                cache: Some(PathBuf::from("/tmp/ttymap-test-cache")),
                areas: None,
            },
            width: 480,
            height: 320,
            theme: ThemeId::Dark,
        };
        roundtrip(&cmd, |decoded| match decoded {
            EngineCommand::Init {
                version,
                width,
                height,
                theme,
                config,
                folders,
                ..
            } => {
                assert_eq!(version, PROTOCOL_VERSION);
                assert_eq!(width, 480);
                assert_eq!(height, 320);
                assert_eq!(theme, ThemeId::Dark);
                assert_eq!(config.cache.disk_mb, Config::default().cache.disk_mb);
                assert_eq!(
                    folders,
                    Folders::Given {
                        cache: Some(PathBuf::from("/tmp/ttymap-test-cache")),
                        areas: None,
                    }
                );
            }
            _ => panic!("expected Init"),
        });
    }

    fn init_frame(version: u32) -> Vec<u8> {
        postcard::to_stdvec(&EngineCommand::Init {
            version,
            config: Config::default(),
            folders: Folders::default(),
            width: 2,
            height: 4,
            theme: ThemeId::Dark,
        })
        .unwrap()
    }

    #[test]
    fn an_init_of_this_version_is_taken() {
        assert_eq!(
            init_version(&init_frame(PROTOCOL_VERSION)),
            Some(PROTOCOL_VERSION)
        );
        assert_eq!(refuse_init(&init_frame(PROTOCOL_VERSION)), None);
    }

    #[test]
    fn an_init_of_another_version_is_refused_by_name() {
        let msg = refuse_init(&init_frame(PROTOCOL_VERSION + 1)).expect("refused");
        assert!(msg.contains("protocol mismatch"), "{msg}");
        assert!(
            msg.contains(&format!("version {}", PROTOCOL_VERSION + 1)),
            "{msg}"
        );
        assert!(
            msg.contains(&format!("ttymap {}", env!("CARGO_PKG_VERSION"))),
            "{msg}"
        );
    }

    #[test]
    fn the_version_is_read_when_the_rest_of_init_changed_shape() {
        let mut frame = postcard::to_stdvec(&(0u32, PROTOCOL_VERSION + 1)).unwrap();
        frame.extend_from_slice(&[0xff; 7]);
        assert_eq!(init_version(&frame), Some(PROTOCOL_VERSION + 1));
        assert!(refuse_init(&frame).is_some());
    }

    #[test]
    fn a_first_command_that_is_not_init_has_no_version() {
        let frame = postcard::to_stdvec(&EngineCommand::Shutdown).unwrap();
        assert_eq!(init_version(&frame), None);
    }

    #[test]
    fn command_resize_round_trips() {
        roundtrip(
            &EngineCommand::Resize {
                width: 200,
                height: 200,
            },
            |d| match d {
                EngineCommand::Resize { width, height } => {
                    assert_eq!(width, 200);
                    assert_eq!(height, 200);
                }
                _ => panic!("expected Resize"),
            },
        );
    }

    #[test]
    fn command_set_theme_round_trips() {
        roundtrip(&EngineCommand::SetTheme(ThemeId::Bright), |d| match d {
            EngineCommand::SetTheme(t) => assert_eq!(t, ThemeId::Bright),
            _ => panic!("expected SetTheme"),
        });
    }

    #[test]
    fn command_set_sky_round_trips() {
        use crate::config::{Sky, SkyTime};
        roundtrip(
            &EngineCommand::SetSky(Sky::Look(SkyTime::Evening)),
            |d| match d {
                EngineCommand::SetSky(s) => assert_eq!(s, Sky::Look(SkyTime::Evening)),
                _ => panic!("expected SetSky"),
            },
        );
    }

    #[test]
    fn command_set_weather_round_trips() {
        use crate::config::Weather;
        for visibility in [None, Some(900.0)] {
            let w = Weather {
                cloud: 0.7,
                visibility,
                rain: 2.5,
                snow: 0.5,
                thunder: 1.0,
            };
            roundtrip(&EngineCommand::SetWeather(w), |d| match d {
                EngineCommand::SetWeather(got) => assert_eq!(got, w),
                _ => panic!("expected SetWeather"),
            });
        }
    }

    #[test]
    fn command_set_labels_visible_round_trips() {
        roundtrip(&EngineCommand::SetLabelsVisible(true), |d| match d {
            EngineCommand::SetLabelsVisible(v) => assert!(v),
            _ => panic!("expected SetLabelsVisible"),
        });
    }

    #[test]
    fn command_set_layer_visible_round_trips() {
        let cmd = EngineCommand::SetLayerVisible {
            layer: "water".to_string(),
            visible: false,
        };
        roundtrip(&cmd, |d| match d {
            EngineCommand::SetLayerVisible { layer, visible } => {
                assert_eq!(layer, "water");
                assert!(!visible);
            }
            _ => panic!("expected SetLayerVisible"),
        });
    }

    #[test]
    fn command_draw_round_trips() {
        let overlays = Overlays {
            inset: None,
            lines: vec![UserPolyline {
                coords: vec![
                    LonLat { lon: 0.0, lat: 0.0 },
                    LonLat {
                        lon: 10.0,
                        lat: 10.0,
                    },
                ],
                color: Indexed(12),
                alts: vec![0.0, 500.0],
                halo: true,
            }],
            marks: vec![UserMark {
                at: LonLat { lon: 1.0, lat: 2.0 },
                alt: 1000.0,
                sea: false,
                text: "x".to_string(),
                color: Indexed(3),
                skip: 0,
            }],
        };
        let viewport = Viewport {
            aspect: 1.0,
            hold: None,
            center: LonLat {
                lon: 13.4,
                lat: 52.5,
            },
            zoom: 6.5,
            width: 160,
            height: 92,
            heading: 0.0,
            view3d: Some(View3d {
                heading: 30.0,
                pitch: 35.0,
                alt: None,
                ..View3d::default()
            }),
        };
        let cmd = EngineCommand::Draw {
            id: 9,
            time: 1_800_000_000.5,
            clock: Some(1_700_000_000.25),
            mode: DrawMode::Wait { max_ms: 30_000 },
            viewport,
            overlays,
        };
        roundtrip(&cmd, |d| match d {
            EngineCommand::Draw {
                id,
                time,
                clock,
                mode,
                viewport,
                overlays,
            } => {
                assert_eq!(id, 9);
                assert_eq!(time, 1_800_000_000.5);
                assert_eq!(clock, Some(1_700_000_000.25));
                assert_eq!(mode, DrawMode::Wait { max_ms: 30_000 });
                assert_eq!(viewport.zoom, 6.5);
                assert_eq!(viewport.center.lon, 13.4);
                assert_eq!(
                    viewport.view3d,
                    Some(View3d {
                        heading: 30.0,
                        pitch: 35.0,
                        alt: None,
                        ..View3d::default()
                    })
                );
                assert_eq!(overlays.lines.len(), 1);
                assert_eq!(overlays.lines[0].color, Indexed(12));
                assert_eq!(overlays.lines[0].alts, [0.0, 500.0]);
                assert_eq!(overlays.marks[0].alt, 1000.0);
                assert_eq!(overlays.marks[0].text, "x");
            }
            _ => panic!("expected Draw"),
        });
    }

    #[test]
    fn object_commands_round_trip() {
        let pose = Pose {
            at: LonLat {
                lon: 138.7,
                lat: 35.4,
            },
            alt: 4000.0,
            sea: true,
            heading: 90.0,
            pitch: 5.0,
            roll: -20.0,
        };
        let model = Object::Model(Model {
            pose,
            segments: std::sync::Arc::from([[0.0, -20.0, 2.0, 0.0, 19.0, 2.0]]),
            scale: 2.0,
            color: Indexed(9),
            faces: std::sync::Arc::from([]),
            face_colors: std::sync::Arc::from([]),
            unlit: false,
            shadow: false,
        });
        let marks = Object::Marks(std::sync::Arc::from([UserMark {
            at: pose.at,
            alt: 3000.0,
            sea: false,
            text: "↗".into(),
            color: Indexed(11),
            skip: 0,
        }]));
        for object in [model, marks] {
            let cmd = EngineCommand::Put {
                id: 7,
                object: object.clone(),
            };
            roundtrip(&cmd, |d| match d {
                EngineCommand::Put { id, object: got } => {
                    assert_eq!(id, 7);
                    assert_eq!(got, object);
                }
                _ => panic!("expected Put"),
            });
        }
        roundtrip(&EngineCommand::Move { id: 7, pose }, |d| match d {
            EngineCommand::Move { id, pose: got } => assert_eq!((id, got), (7, pose)),
            _ => panic!("expected Move"),
        });
        roundtrip(&EngineCommand::Remove { id: 7 }, |d| {
            assert!(matches!(d, EngineCommand::Remove { id: 7 }))
        });
    }

    #[test]
    fn command_shutdown_round_trips() {
        roundtrip(&EngineCommand::Shutdown, |d| {
            assert!(matches!(d, EngineCommand::Shutdown))
        });
    }

    #[test]
    fn event_ready_round_trips() {
        let mut buf = Vec::new();
        write_message(
            &mut buf,
            &EngineEvent::Ready {
                attribution: Some("© OpenStreetMap".into()),
            },
        )
        .unwrap();
        let mut cursor = io::Cursor::new(buf);
        let decoded: EngineEvent = read_message(&mut cursor).unwrap();
        match decoded {
            EngineEvent::Ready { attribution } => {
                assert_eq!(attribution.as_deref(), Some("© OpenStreetMap"));
            }
            _ => panic!("expected Ready"),
        }
    }

    #[test]
    fn event_frame_ready_round_trips() {
        use crate::map::render::frame::MapCell;
        let frame = MapFrame::new(
            vec![MapCell {
                ch: 'a',
                fg: Indexed(1),
                bg: Indexed(0),
            }],
            1,
            1,
        );
        let mut buf = Vec::new();
        write_message(&mut buf, &EngineEvent::FrameReady(Box::new(frame), 4)).unwrap();
        let mut cursor = io::Cursor::new(buf);
        let decoded: EngineEvent = read_message(&mut cursor).unwrap();
        match decoded {
            EngineEvent::FrameReady(f, draw) => {
                assert_eq!(draw, 4);
                assert_eq!(f.cols, 1);
                assert_eq!(f.rows, 1);
                assert_eq!(f.cells.len(), 1);
                assert_eq!(f.cells[0].ch, 'a');
            }
            other => panic!("expected FrameReady, got {other:?}"),
        }
    }

    #[test]
    fn over_size_length_prefix_is_rejected() {
        let mut buf = Vec::new();
        let huge = (MAX_MESSAGE_BYTES + 1).to_le_bytes();
        buf.extend_from_slice(&huge);
        let mut cursor = io::Cursor::new(buf);
        let err = read_message::<EngineCommand, _>(&mut cursor).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
    }

    #[test]
    fn truncated_message_surfaces_as_unexpected_eof() {
        // Length prefix says 100 bytes, payload is empty.
        let mut buf = Vec::new();
        buf.extend_from_slice(&100u32.to_le_bytes());
        let mut cursor = io::Cursor::new(buf);
        let err = read_message::<EngineCommand, _>(&mut cursor).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::UnexpectedEof);
    }
}
