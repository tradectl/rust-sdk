//! A bot's log files for a download: the bot serves them over its API
//! (`/v1/logs/files`, `/v1/logs/file`), the Lab reads a local bot's folder
//! with the same code.
//!
//! A file is read in chunks that join into one `.gz`: a past day's `.gz` as it
//! is, a plain `.log` as one gzip member per chunk (joined members are a valid
//! gzip file).

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::Path;

use flate2::write::GzEncoder;
use flate2::Compression;
use serde::{Deserialize, Serialize};

/// Bytes of a plain log per chunk (about a tenth of it goes over the wire).
const PLAIN_CHUNK: u64 = 4 << 20;
/// Bytes of a `.gz` per chunk.
const GZ_CHUNK: u64 = 512 << 10;
/// A chunk is halved at most this many times (16 KB of a `.gz`).
pub const MAX_SHRINK: u32 = 5;

/// Response header of `/v1/logs/file`: the offset of the next chunk.
pub const NEXT_HEADER: &str = "x-log-next";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogFile {
    pub name: String,
    /// Size on the bot's disk, as it is there (plain or gzipped).
    pub bytes: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogFiles {
    /// `false`: the bot keeps no log files (`retentionDays: 0`).
    pub kept: bool,
    pub files: Vec<LogFile>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LogChunk {
    pub data: Vec<u8>,
    /// Where the next chunk starts, in the file on disk.
    pub next: u64,
}

/// A log file's plain name: no path, nothing hidden, `.log` or `.log.gz`.
/// Checked by the side that opens the file and by the side that saves it.
pub fn valid_log_name(name: &str) -> bool {
    (name.ends_with(".log") || name.ends_with(".log.gz"))
        && name.len() <= 255
        && !name.starts_with('.')
        && !name.chars().any(|c| c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|'))
}

/// The log files in `dir`, by name. Empty files are left out, and so is a
/// `.gz` the janitor is still writing (its `.log` is there until it is done).
pub fn list_log_files(dir: &Path) -> io::Result<Vec<LogFile>> {
    let mut files = Vec::new();
    for e in std::fs::read_dir(dir)? {
        let e = e?;
        // A file the janitor removed since is no error.
        let Ok(meta) = std::fs::symlink_metadata(e.path()) else { continue };
        let Ok(name) = e.file_name().into_string() else { continue };
        if meta.is_file() && meta.len() > 0 && valid_log_name(&name) {
            files.push(LogFile { name, bytes: meta.len() });
        }
    }
    let plain: Vec<String> = files.iter().filter(|f| !f.name.ends_with(".gz")).map(|f| format!("{}.gz", f.name)).collect();
    files.retain(|f| !plain.contains(&f.name));
    files.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(files)
}

/// One chunk of `name` from `offset`, its size halved `shrink` times for a
/// slow link; past the end `data` is empty. A name that is no log file of
/// `dir` is `NotFound`.
pub fn read_log_chunk(dir: &Path, name: &str, offset: u64, shrink: u32) -> io::Result<LogChunk> {
    let path = dir.join(name);
    if !valid_log_name(name) || !std::fs::symlink_metadata(&path)?.is_file() {
        return Err(io::ErrorKind::NotFound.into());
    }
    let mut f = File::open(&path)?;
    f.seek(SeekFrom::Start(offset))?;
    let gz = name.ends_with(".gz");
    let mut raw = Vec::new();
    f.take((if gz { GZ_CHUNK } else { PLAIN_CHUNK }) >> shrink.min(MAX_SHRINK)).read_to_end(&mut raw)?;
    let next = offset + raw.len() as u64;
    if gz || raw.is_empty() {
        return Ok(LogChunk { data: raw, next });
    }
    // Fast: a trading bot compresses this.
    let mut enc = GzEncoder::new(Vec::with_capacity(raw.len() / 8), Compression::fast());
    enc.write_all(&raw)?;
    Ok(LogChunk { data: enc.finish()?, next })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::logging::janitor::tests::tempdir_lite::TempDir;

    fn dir(label: &str) -> TempDir {
        TempDir::new(label).unwrap()
    }

    fn read_all(dir: &Path, name: &str, shrink: u32) -> (Vec<u8>, usize) {
        let (mut out, mut at, mut chunks) = (Vec::new(), 0, 0);
        loop {
            let c = read_log_chunk(dir, name, at, shrink).unwrap();
            if c.data.is_empty() {
                return (out, chunks);
            }
            out.extend(c.data);
            at = c.next;
            chunks += 1;
        }
    }

    fn unzip(gz: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        flate2::read::MultiGzDecoder::new(gz).read_to_end(&mut out).unwrap();
        out
    }

    #[test]
    fn lists_logs_only_and_not_a_half_written_gz() {
        let d = dir("log-list");
        for (n, text) in [
            ("bot.2026-12-23.log.gz", "z"),
            ("bot.2026-12-24.log", "today"),
            ("bot.2026-12-24.log.gz", "half"),
            ("bot.stderr.log", "panic"),
            ("bot.2026-12-22.log", ""),
            ("config.json", "secret"),
            (".hidden.log", "x"),
        ] {
            std::fs::write(d.path().join(n), text).unwrap();
        }
        std::fs::create_dir(d.path().join("folder.log")).unwrap();
        let names: Vec<_> = list_log_files(d.path()).unwrap().into_iter().map(|f| (f.name, f.bytes)).collect();
        assert_eq!(names, [("bot.2026-12-23.log.gz".into(), 1), ("bot.2026-12-24.log".into(), 5), ("bot.stderr.log".to_string(), 5)]);
    }

    #[test]
    fn chunks_of_a_plain_log_join_into_one_gz() {
        let d = dir("log-chunks");
        let text: Vec<u8> = (0..900_000).flat_map(|i| format!("line {i}\n").into_bytes()).collect();
        assert!(text.len() as u64 > 2 * PLAIN_CHUNK);
        std::fs::write(d.path().join("bot.2026-12-24.log"), &text).unwrap();
        let (gz, chunks) = read_all(d.path(), "bot.2026-12-24.log", 0);
        assert_eq!(chunks, 3);
        assert!(gz.len() < text.len() / 3);
        assert_eq!(unzip(&gz), text);
        let (gz, chunks) = read_all(d.path(), "bot.2026-12-24.log", 1);
        assert_eq!((chunks, unzip(&gz) == text), (6, true), "half the size for a slow link");
    }

    #[test]
    fn a_gz_comes_as_it_is() {
        let d = dir("log-gz");
        let bytes: Vec<u8> = (0..GZ_CHUNK as usize + 7).map(|i| (i * 31 % 251) as u8).collect();
        std::fs::write(d.path().join("bot.2026-12-23.log.gz"), &bytes).unwrap();
        assert_eq!(read_all(d.path(), "bot.2026-12-23.log.gz", 0), (bytes, 2));
    }

    #[test]
    fn no_way_out_of_the_folder() {
        let d = dir("log-escape");
        let logs = d.path().join("logs");
        std::fs::create_dir(&logs).unwrap();
        std::fs::write(d.path().join("other.log"), "x").unwrap();
        std::fs::write(logs.join("config.json"), "x").unwrap();
        let abs = d.path().join("other.log");
        for name in ["../other.log", abs.to_str().unwrap(), "config.json", "..", "", "no.log", "c:other.log"] {
            assert_eq!(read_log_chunk(&logs, name, 0, 0).unwrap_err().kind(), io::ErrorKind::NotFound, "{name}");
        }
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&abs, logs.join("link.log")).unwrap();
            assert!(list_log_files(&logs).unwrap().is_empty());
            assert_eq!(read_log_chunk(&logs, "link.log", 0, 0).unwrap_err().kind(), io::ErrorKind::NotFound);
        }
    }
}
