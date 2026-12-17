//! `ttymap --record FILE`: every command the app sends the engine, with
//! its time, as JSON lines. The first line names the engine protocol
//! version; `ttymap replay` reads only files of its own version.

use std::fs::File;
use std::io::{self, BufRead, BufReader, BufWriter, Write};
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use serde::{Deserialize, Serialize};
use ttymap_engine::ipc::{EngineCommand, PROTOCOL_VERSION};

#[derive(Serialize, Deserialize)]
struct Header {
    ttymap_recording: u32,
}

#[derive(Serialize)]
struct Line<'a> {
    t: f64,
    command: &'a EngineCommand,
}

#[derive(Deserialize)]
struct OwnedLine {
    t: f64,
    command: EngineCommand,
}

/// A command and the seconds since recording began that it was sent.
pub type Recorded = (f64, EngineCommand);

pub struct Recorder {
    out: Mutex<Box<dyn Write + Send>>,
    start: Instant,
    failed: AtomicBool,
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
            },
        )?;
        out.write_all(b"\n")?;
        out.flush()?;
        Ok(Self {
            out: Mutex::new(out),
            start: Instant::now(),
            failed: AtomicBool::new(false),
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
                cache_dir: Some(_),
                width,
                height,
                theme,
            } => {
                stripped = EngineCommand::Init {
                    version: *version,
                    config: config.clone(),
                    cache_dir: None,
                    width: *width,
                    height: *height,
                    theme: *theme,
                };
                &stripped
            }
            other => other,
        };
        let Ok(mut out) = self.out.lock() else {
            return;
        };
        let written = serde_json::to_writer(&mut *out, &Line { t, command })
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

/// The commands in a recording, refusing one of another protocol version.
pub fn read(path: &Path) -> Result<Vec<Recorded>, String> {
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
    let mut commands = Vec::new();
    for (n, line) in lines.enumerate() {
        let line = line.map_err(|e| format!("{name}: {e}"))?;
        if line.is_empty() {
            continue;
        }
        let OwnedLine { t, command } =
            serde_json::from_str(&line).map_err(|e| format!("{name}, line {}: {e}", n + 2))?;
        commands.push((t, command));
    }
    Ok(commands)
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
            cache_dir: Some("/home/someone/.cache/ttymap".into()),
            width: 4,
            height: 8,
            theme: Default::default(),
        });
        let text = String::from_utf8(buf.0.lock().unwrap().clone()).unwrap();
        assert!(!text.contains("someone"), "{text}");
        let path = temp("init", &text);
        let read = read(&path).unwrap();
        assert!(matches!(
            read[..],
            [(
                _,
                EngineCommand::Init {
                    cache_dir: None,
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

    #[test]
    fn a_file_that_is_no_recording_is_refused() {
        let e = read(&temp("other", "hello\n")).unwrap_err();
        assert!(e.ends_with("is not a ttymap recording"), "{e}");
    }
}
