//! `ttymap --record FILE`: every command the app sends the engine, with
//! its time, as JSON lines, and beside them the cells the app drew over
//! the map each frame, as what changed since the frame before. The first
//! line names the engine protocol version and the file's format;
//! `ttymap replay` reads only files of its own protocol version.

use std::collections::HashMap;
use std::fs::File;
use std::io::{self, BufRead, BufReader, BufWriter, Write};
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use compact_str::CompactString;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use serde::{Deserialize, Serialize};
use ttymap_engine::ipc::{EngineCommand, Folders, PROTOCOL_VERSION};
use ttymap_tui::grid::{Grid, Over};

/// The format that holds the cells drawn over the map; files of format 1
/// hold the engine's commands alone.
pub const FORMAT: u32 = 2;

#[derive(Serialize, Deserialize)]
struct Header {
    ttymap_recording: u32,
    #[serde(default = "format_1")]
    format: u32,
}

fn format_1() -> u32 {
    1
}

#[derive(Serialize)]
struct Line<'a> {
    t: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    command: Option<&'a EngineCommand>,
    #[serde(skip_serializing_if = "Option::is_none")]
    over: Option<&'a OverChange>,
}

#[derive(Deserialize)]
struct OwnedLine {
    t: f64,
    command: Option<EngineCommand>,
    over: Option<OverChange>,
}

/// A command and the seconds since recording began that it was sent.
pub type Recorded = (f64, EngineCommand);

/// What a recording holds.
#[derive(Debug, Default)]
pub struct Recording {
    pub commands: Vec<Recorded>,
    /// The cells drawn over the map, as they changed, with their time.
    pub over: Vec<(f64, OverChange)>,
    /// Whether the file has a stream of the cells drawn over the map:
    /// one recorded before it had (format 1) holds the map alone.
    pub has_over: bool,
}

/// How the cells drawn over the map changed since the frame before.
#[derive(Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct OverChange {
    /// A new screen size, `[x, y, width, height]`: every cell before is gone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    area: Option<[u16; 4]>,
    /// Styles new to the recording; runs and cells name them by their
    /// place among every style so far.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    styles: Vec<StyleCode>,
    /// Runs `[x, y, n]` of cells nothing is drawn in any more.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    clear: Vec<[u16; 3]>,
    /// Runs `[x, y, style, text]` of cells of one character each.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    text: Vec<(u16, u16, u32, String)>,
    /// Single cells of any other kind.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    cells: Vec<CellCode>,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize, PartialEq)]
struct StyleCode {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    fg: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    bg: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    ul: Option<String>,
    #[serde(default, skip_serializing_if = "is_zero")]
    add: u16,
    #[serde(default, skip_serializing_if = "is_zero")]
    sub: u16,
}

fn is_zero(n: &u16) -> bool {
    *n == 0
}

#[derive(Debug, Serialize, Deserialize, PartialEq)]
struct CellCode {
    x: u16,
    y: u16,
    style: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    symbol: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    cut_wide: bool,
}

impl StyleCode {
    fn of(style: Style) -> Self {
        let name = |c: Option<Color>| c.map(|c| c.to_string());
        Self {
            fg: name(style.fg),
            bg: name(style.bg),
            ul: name(style.underline_color),
            add: style.add_modifier.bits(),
            sub: style.sub_modifier.bits(),
        }
    }

    fn style(&self) -> Result<Style, String> {
        let color = |c: &Option<String>| {
            c.as_deref()
                .map(|c| c.parse::<Color>().map_err(|_| format!("no color {c:?}")))
                .transpose()
        };
        let mut style = Style::new();
        style.fg = color(&self.fg)?;
        style.bg = color(&self.bg)?;
        style.underline_color = color(&self.ul)?;
        style.add_modifier = Modifier::from_bits_truncate(self.add);
        style.sub_modifier = Modifier::from_bits_truncate(self.sub);
        Ok(style)
    }
}

/// The recorder's side of the cells drawn over the map: the grid as last
/// written and the styles named so far.
#[derive(Default)]
struct OverState {
    last: Option<Grid>,
    styles: HashMap<Style, u32>,
}

impl OverState {
    /// What changed from the last grid written to `grid`; `None` when
    /// nothing did.
    fn change(&mut self, grid: &Grid) -> Option<OverChange> {
        let area = grid.area();
        let mut change = OverChange::default();
        let last = match &mut self.last {
            Some(last) if last.area() == area => last,
            last => {
                change.area = Some([area.x, area.y, area.width, area.height]);
                last.insert(Grid::new(area))
            }
        };
        let mut changed: Vec<(u16, u16)> = grid
            .drawn()
            .filter(|&(x, y, over)| last.get(x, y) != Some(over))
            .map(|(x, y, _)| (x, y))
            .chain(
                last.drawn()
                    .filter(|&(x, y, _)| grid.get(x, y).is_none())
                    .map(|(x, y, _)| (x, y)),
            )
            .collect();
        if changed.is_empty() && change.area.is_none() {
            return None;
        }
        changed.sort_unstable_by_key(|&(x, y)| (y, x));
        changed.dedup();
        let mut run: Option<(u16, u16, u32, String, u16)> = None;
        let flush = |run: &mut Option<(u16, u16, u32, String, u16)>, change: &mut OverChange| {
            if let Some((x, y, style, text, _)) = run.take() {
                change.text.push((x, y, style, text));
            }
        };
        for (x, y) in changed {
            let now = grid.get(x, y).cloned();
            last.set(x, y, now.clone());
            let Some(over) = now else {
                flush(&mut run, &mut change);
                match change.clear.last_mut() {
                    Some([cx, cy, n]) if *cy == y && *cx + *n == x => *n += 1,
                    _ => change.clear.push([x, y, 1]),
                }
                continue;
            };
            let next = self.styles.len() as u32;
            let style = *self.styles.entry(over.style).or_insert_with(|| {
                change.styles.push(StyleCode::of(over.style));
                next
            });
            let single = over
                .symbol
                .as_deref()
                .filter(|s| s.chars().count() == 1 && !over.cut_wide);
            let Some(symbol) = single else {
                flush(&mut run, &mut change);
                change.cells.push(CellCode {
                    x,
                    y,
                    style,
                    symbol: over.symbol.as_deref().map(str::to_owned),
                    cut_wide: over.cut_wide,
                });
                continue;
            };
            match &mut run {
                Some((rx, ry, rs, text, n)) if *ry == y && *rx + *n == x && *rs == style => {
                    text.push_str(symbol);
                    *n += 1;
                }
                _ => {
                    flush(&mut run, &mut change);
                    run = Some((x, y, style, symbol.to_owned(), 1));
                }
            }
        }
        flush(&mut run, &mut change);
        Some(change)
    }
}

/// A replay's side of the cells drawn over the map: the grid so far and
/// the styles named so far.
#[derive(Default)]
pub struct OverReader {
    grid: Option<Grid>,
    styles: Vec<Style>,
}

impl OverReader {
    /// The cells drawn over the map, `None` before the first change.
    pub fn grid(&self) -> Option<&Grid> {
        self.grid.as_ref()
    }

    /// Bring the grid up to `change`.
    pub fn apply(&mut self, change: &OverChange) -> Result<(), String> {
        if let Some([x, y, width, height]) = change.area {
            self.grid = Some(Grid::new(Rect::new(x, y, width, height)));
        }
        for code in &change.styles {
            self.styles.push(code.style()?);
        }
        let Some(grid) = &mut self.grid else {
            return Err("cells drawn over the map before its size".into());
        };
        let style = |n: u32| {
            self.styles
                .get(n as usize)
                .copied()
                .ok_or_else(|| format!("no style {n}"))
        };
        for &[x, y, n] in &change.clear {
            for i in 0..n {
                grid.set(x + i, y, None);
            }
        }
        for (x, y, s, text) in &change.text {
            let style = style(*s)?;
            for (i, ch) in text.chars().enumerate() {
                let symbol = CompactString::from(&*ch.encode_utf8(&mut [0; 4]));
                let over = Over {
                    symbol: Some(symbol),
                    style,
                    cut_wide: false,
                };
                grid.set(x + i as u16, *y, Some(over));
            }
        }
        for cell in &change.cells {
            let over = Over {
                symbol: cell.symbol.as_deref().map(CompactString::from),
                style: style(cell.style)?,
                cut_wide: cell.cut_wide,
            };
            grid.set(cell.x, cell.y, Some(over));
        }
        Ok(())
    }
}

pub struct Recorder {
    out: Mutex<Box<dyn Write + Send>>,
    start: Instant,
    failed: AtomicBool,
    over: Mutex<OverState>,
}

impl Recorder {
    pub fn create(path: &Path) -> io::Result<Self> {
        Self::to(Box::new(BufWriter::new(File::create(path)?)))
    }

    pub(crate) fn to(mut out: Box<dyn Write + Send>) -> io::Result<Self> {
        serde_json::to_writer(
            &mut out,
            &Header {
                ttymap_recording: PROTOCOL_VERSION,
                format: FORMAT,
            },
        )?;
        out.write_all(b"\n")?;
        out.flush()?;
        Ok(Self {
            out: Mutex::new(out),
            start: Instant::now(),
            failed: AtomicBool::new(false),
            over: Mutex::default(),
        })
    }

    /// Write `command` with the time now. The tile cache's path stays
    /// out: it is this machine's, and a replay uses its own.
    pub fn write(&self, command: &EngineCommand) {
        let t = self.start.elapsed().as_secs_f64();
        let stripped;
        let command = match command {
            EngineCommand::Init {
                version,
                config,
                folders,
                width,
                height,
                theme,
            } if *folders != Folders::default() => {
                stripped = EngineCommand::Init {
                    version: *version,
                    config: config.clone(),
                    folders: Folders::default(),
                    width: *width,
                    height: *height,
                    theme: *theme,
                };
                &stripped
            }
            other => other,
        };
        self.line(&Line {
            t,
            command: Some(command),
            over: None,
        });
    }

    /// Write the cells drawn over the map in this frame, as what changed
    /// since the last frame written; nothing when nothing did.
    pub fn write_over(&self, grid: &Grid) {
        let t = self.start.elapsed().as_secs_f64();
        let Ok(mut state) = self.over.lock() else {
            return;
        };
        if let Some(change) = state.change(grid) {
            self.line(&Line {
                t,
                command: None,
                over: Some(&change),
            });
        }
    }

    fn line(&self, line: &Line<'_>) {
        let Ok(mut out) = self.out.lock() else {
            return;
        };
        let written = serde_json::to_writer(&mut *out, line)
            .map_err(io::Error::from)
            .and_then(|()| out.write_all(b"\n"))
            .and_then(|()| out.flush());
        if let Err(e) = written
            && !self.failed.swap(true, Ordering::Relaxed)
        {
            log::error!("--record: cannot write: {e}");
        }
    }
}

/// What a recording holds, refusing one of another protocol version.
pub fn read(path: &Path) -> Result<Recording, String> {
    let name = path.display();
    let file = File::open(path).map_err(|e| format!("{name}: {e}"))?;
    let mut lines = BufReader::new(file).lines();
    let first = lines
        .next()
        .transpose()
        .map_err(|e| format!("{name}: {e}"))?
        .unwrap_or_default();
    let Ok(Header {
        ttymap_recording: version,
        format,
    }) = serde_json::from_str(&first)
    else {
        return Err(format!("{name} is not a ttymap recording"));
    };
    if version != PROTOCOL_VERSION {
        return Err(format!(
            "{name} was recorded with engine protocol {version}, and this ttymap speaks \
             {PROTOCOL_VERSION}: record it again with this ttymap"
        ));
    }
    if format > FORMAT {
        return Err(format!(
            "{name} is a recording of format {format}, newer than this ttymap reads ({FORMAT})"
        ));
    }
    let mut recording = Recording {
        has_over: format >= FORMAT,
        ..Recording::default()
    };
    for (n, line) in lines.enumerate() {
        let line = line.map_err(|e| format!("{name}: {e}"))?;
        if line.is_empty() {
            continue;
        }
        let OwnedLine { t, command, over } =
            serde_json::from_str(&line).map_err(|e| format!("{name}, line {}: {e}", n + 2))?;
        if let Some(command) = command {
            recording.commands.push((t, command));
        }
        if let Some(over) = over {
            recording.over.push((t, over));
        }
    }
    Ok(recording)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[derive(Clone, Default)]
    struct Shared(Arc<Mutex<Vec<u8>>>);

    impl Write for Shared {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(buf);
            Ok(buf.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    fn temp(name: &str, text: &str) -> std::path::PathBuf {
        let path =
            std::env::temp_dir().join(format!("ttymap-record-{}-{name}", std::process::id()));
        std::fs::write(&path, text).unwrap();
        path
    }

    #[test]
    fn the_cache_path_is_left_out() {
        let buf = Shared::default();
        let recorder = Recorder::to(Box::new(buf.clone())).unwrap();
        recorder.write(&EngineCommand::Init {
            version: PROTOCOL_VERSION,
            config: Default::default(),
            folders: Folders::Given {
                cache: Some("/home/someone/.cache/ttymap".into()),
                areas: Some("/home/someone/.local/share/ttymap/areas".into()),
            },
            width: 4,
            height: 8,
            theme: Default::default(),
        });
        let text = String::from_utf8(buf.0.lock().unwrap().clone()).unwrap();
        assert!(!text.contains("someone"), "{text}");
        let path = temp("init", &text);
        let read = read(&path).unwrap();
        assert!(matches!(
            read.commands[..],
            [(
                _,
                EngineCommand::Init {
                    folders: Folders::Given {
                        cache: None,
                        areas: None
                    },
                    width: 4,
                    ..
                }
            )]
        ));
    }

    #[test]
    fn a_recording_of_another_version_is_refused_by_name() {
        let path = temp(
            "old",
            &format!("{{\"ttymap_recording\":{}}}\n", PROTOCOL_VERSION - 1),
        );
        let e = read(&path).unwrap_err();
        assert!(
            e.contains(&format!(
                "recorded with engine protocol {}, and this ttymap speaks {PROTOCOL_VERSION}",
                PROTOCOL_VERSION - 1
            )),
            "{e}"
        );
    }

    /// Every cell of `grid`, `None` where nothing is drawn.
    fn cells(grid: &Grid) -> Vec<Option<Over>> {
        let a = grid.area();
        (a.top()..a.bottom())
            .flat_map(|y| (a.left()..a.right()).map(move |x| (x, y)))
            .map(|(x, y)| grid.get(x, y).cloned())
            .collect()
    }

    #[test]
    fn the_cells_drawn_over_the_map_come_back_frame_by_frame() {
        let area = Rect::new(0, 0, 12, 3);
        let mut frames = Vec::new();
        let mut grid = Grid::new(area);
        grid.set_stringn(1, 0, "ALT 1200", 12, Style::new().fg(Color::Indexed(214)));
        grid.set_stringn(0, 1, "東京a", 12, Style::new().fg(Color::Rgb(1, 2, 3)));
        grid.cover(Rect::new(2, 2, 3, 1));
        frames.push(grid.clone());
        grid.clear(area);
        grid.set_stringn(1, 0, "ALT 1210", 12, Style::new().fg(Color::Indexed(214)));
        grid.set_style(
            Rect::new(5, 1, 2, 1),
            Style::new()
                .bg(Color::LightCyan)
                .add_modifier(Modifier::BOLD),
        );
        grid.set_bg(9, 2, Some(Color::Reset));
        frames.push(grid.clone());
        frames.push(grid.clone());
        grid.clear(area);
        frames.push(grid.clone());
        let wider = Rect::new(0, 0, 14, 3);
        grid.clear(wider);
        grid.set_stringn(10, 2, "°é", 4, Style::new().underline_color(Color::Gray));
        frames.push(grid.clone());

        let buf = Shared::default();
        let recorder = Recorder::to(Box::new(buf.clone())).unwrap();
        for frame in &frames {
            recorder.write_over(frame);
        }
        let text = String::from_utf8(buf.0.lock().unwrap().clone()).unwrap();
        assert_eq!(text.lines().count(), 1 + frames.len() - 1, "{text}");
        let recording = read(&temp("over", &text)).unwrap();
        assert!(recording.has_over);
        assert!(recording.commands.is_empty());

        let mut reader = OverReader::default();
        let mut replayed = recording.over.iter();
        for (n, frame) in frames.iter().enumerate() {
            if n != 2 {
                reader.apply(&replayed.next().unwrap().1).unwrap();
            }
            let grid = reader.grid().unwrap();
            assert_eq!(grid.area(), frame.area(), "frame {n}");
            assert_eq!(cells(grid), cells(frame), "frame {n}");
        }
    }

    #[test]
    fn every_color_comes_back() {
        let mut colors = vec![
            Color::Reset,
            Color::Black,
            Color::Red,
            Color::Green,
            Color::Yellow,
            Color::Blue,
            Color::Magenta,
            Color::Cyan,
            Color::Gray,
            Color::DarkGray,
            Color::LightRed,
            Color::LightGreen,
            Color::LightYellow,
            Color::LightBlue,
            Color::LightMagenta,
            Color::LightCyan,
            Color::White,
            Color::Rgb(0, 128, 255),
        ];
        colors.extend((0..=255).map(Color::Indexed));
        for color in colors {
            let style = Style::new().fg(color).bg(color).underline_color(color);
            assert_eq!(StyleCode::of(style).style(), Ok(style), "{color:?}");
        }
    }

    #[test]
    fn a_recording_from_before_the_cells_over_the_map_has_none() {
        let text = format!(
            "{{\"ttymap_recording\":{PROTOCOL_VERSION}}}\n{{\"t\":0.5,\"command\":\"Shutdown\"}}\n"
        );
        let recording = read(&temp("format1", &text)).unwrap();
        assert!(!recording.has_over);
        assert_eq!(recording.commands.len(), 1);
    }

    #[test]
    fn a_file_that_is_no_recording_is_refused() {
        let e = read(&temp("other", "hello\n")).unwrap_err();
        assert!(e.ends_with("is not a ttymap recording"), "{e}");
    }
}
