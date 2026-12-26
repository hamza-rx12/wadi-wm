//! Every file that one load of the configuration looked at, also the ones
//! that did not exist. A host watches them to reload on a save, and a new
//! file that a failed load was missing counts too.
//!
//! One load owns one `Sources`. It reads each path once, so the fingerprint
//! describes exactly what the load saw. The texts are only for errors and go
//! when the load ends. Later reads, by a key callback that calls require,
//! pass through and change nothing.
use super::read_source;
use std::{
    cell::RefCell,
    collections::BTreeMap,
    io,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    rc::Rc,
};

/// More files than any configuration needs. Lua can name a module in a loop.
const MAX_FILES: usize = 4096;
const MAX_BYTES: usize = 16 * 1024 * 1024;

/// A file that a load tried, and what it found.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "nested", derive(serde::Serialize, serde::Deserialize))]
struct Tracked {
    #[cfg_attr(feature = "nested", serde(with = "wire"))]
    path: PathBuf,
    /// A hash of the text. None if there was no regular file to read.
    content: Option<u64>,
}

/// What a load tried to read, kept after a load that worked and after one
/// that failed.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "nested", derive(serde::Serialize, serde::Deserialize))]
pub struct Tried {
    files: Box<[Tracked]>,
    fingerprint: u64,
}

impl Default for Tried {
    fn default() -> Self {
        Self::new(Vec::new())
    }
}

// The hash only has to notice a change, and has to stay the same in every
// process and release. FNV-1a does both without a dependency.
const BASIS: u64 = 0xcbf2_9ce4_8422_2325;

fn fnv(mut hash: u64, bytes: &[u8]) -> u64 {
    for byte in bytes {
        hash = (hash ^ u64::from(*byte)).wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

fn hash(text: &str) -> u64 {
    fnv(BASIS, text.as_bytes())
}

// The next step, which watches these files, is the only user.
// Only Wadi's own compositor watches files.
#[allow(dead_code)]
impl Tried {
    /// Sorted, without repeats.
    pub fn paths(&self) -> impl Iterator<Item = &Path> {
        self.files.iter().map(|file| file.path.as_path())
    }

    /// Changes when a path appears, goes or has other text.
    pub fn fingerprint(&self) -> u64 {
        self.fingerprint
    }

    /// Whether every file is as the load found it. This reads them again.
    pub fn unchanged(&self) -> bool {
        let now = self.files.iter().map(|file| Tracked {
            path: file.path.clone(),
            content: read_source(&file.path)
                .ok()
                .flatten()
                .map(|text| hash(&text)),
        });
        Self::new(now.collect()).fingerprint == self.fingerprint
    }
}

impl Tried {
    /// The files must be sorted by path, without repeats.
    fn new(files: Vec<Tracked>) -> Self {
        let fingerprint = files.iter().fold(BASIS, |hash, file| {
            let hash = fnv(fnv(hash, file.path.as_os_str().as_bytes()), &[0]);
            match file.content {
                Some(content) => fnv(fnv(hash, &[1]), &content.to_le_bytes()),
                None => fnv(hash, &[0xff]),
            }
        });
        Self {
            files: files.into(),
            fingerprint,
        }
    }

    /// Among the paths that had a file, which one is this chunk name.
    pub(super) fn chunk(&self, name: &str) -> Chunk {
        let present = self.files.iter().filter(|f| f.content.is_some());
        resolve(present.map(|f| f.path.as_path()), name)
    }
}

/// Which file a Lua chunk name is.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Chunk {
    File(PathBuf),
    /// A shortened name that fits more than one file.
    Ambiguous,
    /// Not a file of the configuration, such as `[C]` or the loader.
    Foreign,
}

/// Lua shortens a long name to `...` and its last bytes, so match the end.
fn resolve<'a>(mut files: impl Iterator<Item = &'a Path>, name: &str) -> Chunk {
    let Some(tail) = name.strip_prefix("...") else {
        let wanted = Path::new(name);
        return files
            .find(|path| *path == wanted)
            .map_or(Chunk::Foreign, |path| Chunk::File(path.to_owned()));
    };
    let mut found = files.filter(|path| path.as_os_str().as_bytes().ends_with(tail.as_bytes()));
    match (found.next(), found.next()) {
        (Some(path), None) => Chunk::File(path.to_owned()),
        (Some(_), Some(_)) => Chunk::Ambiguous,
        _ => Chunk::Foreign,
    }
}

enum Outcome {
    Absent,
    Text(Rc<str>),
    Failed(io::ErrorKind, String),
}

#[derive(Default)]
struct Book {
    files: BTreeMap<PathBuf, Outcome>,
    bytes: usize,
    closed: bool,
}

/// Shared by the loader, which Lua calls, and by the code around it.
#[derive(Clone, Default)]
pub struct Sources(Rc<RefCell<Book>>);

impl Sources {
    /// What `read_source` returns, and a note of the path.
    pub fn read(&self, path: &Path) -> io::Result<Option<String>> {
        let mut book = self.0.borrow_mut();
        if book.closed {
            drop(book);
            return read_source(path);
        }
        if let Some(seen) = book.files.get(path) {
            return match seen {
                Outcome::Absent => Ok(None),
                Outcome::Text(text) => Ok(Some(text.to_string())),
                Outcome::Failed(kind, message) => Err(io::Error::new(*kind, message.clone())),
            };
        }
        if book.files.len() >= MAX_FILES {
            return Err(io::Error::other("configuration uses too many files"));
        }
        let result = read_source(path);
        let outcome = match &result {
            Ok(None) => Outcome::Absent,
            Ok(Some(text)) => {
                if book.bytes + text.len() > MAX_BYTES {
                    return Err(io::Error::other("configuration files exceed 16 MiB"));
                }
                book.bytes += text.len();
                Outcome::Text(text.as_str().into())
            }
            Err(e) => Outcome::Failed(e.kind(), e.to_string()),
        };
        book.files.insert(path.to_owned(), outcome);
        result
    }

    /// Record text that arrived another way, such as a test's script.
    pub fn note(&self, path: &Path, text: &str) {
        let mut book = self.0.borrow_mut();
        if !book.closed && !book.files.contains_key(path) {
            book.bytes += text.len();
            book.files
                .insert(path.to_owned(), Outcome::Text(text.into()));
        }
    }

    /// DIR/KIND/NAME/init.lua in the first folder that has it. A file that is
    /// there but cannot be read counts, so the load can say why.
    pub fn find<'a>(
        &self,
        dirs: impl IntoIterator<Item = &'a PathBuf>,
        kind: &str,
        name: &str,
    ) -> Option<PathBuf> {
        dirs.into_iter()
            .map(|dir| dir.join(kind).join(name).join("init.lua"))
            .find(|path| !matches!(self.read(path), Ok(None)))
    }

    /// The file that this chunk name is, among those with text.
    pub(super) fn chunk(&self, name: &str) -> Chunk {
        let book = self.0.borrow();
        let present = book
            .files
            .iter()
            .filter(|(_, outcome)| matches!(outcome, Outcome::Text(_)));
        resolve(present.map(|(path, _)| path.as_path()), name)
    }

    pub(super) fn text(&self, path: &Path) -> Option<Rc<str>> {
        match self.0.borrow().files.get(path) {
            Some(Outcome::Text(text)) => Some(Rc::clone(text)),
            _ => None,
        }
    }

    /// End the load. The texts go, and later reads change nothing.
    pub fn finish(&self) -> Tried {
        let mut book = self.0.borrow_mut();
        book.closed = true;
        book.bytes = 0;
        let files = std::mem::take(&mut book.files);
        Tried::new(
            files
                .into_iter()
                .map(|(path, outcome)| Tracked {
                    path,
                    content: match outcome {
                        Outcome::Text(text) => Some(hash(&text)),
                        Outcome::Absent | Outcome::Failed(..) => None,
                    },
                })
                .collect(),
        )
    }
}

/// A path is bytes on Linux, not always text. The IPC must carry any of them.
#[cfg(feature = "nested")]
mod wire {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};
    use std::{
        ffi::OsString,
        os::unix::ffi::{OsStrExt, OsStringExt},
        path::{Path, PathBuf},
    };

    pub fn serialize<S: Serializer>(path: &Path, to: S) -> Result<S::Ok, S::Error> {
        path.as_os_str().as_bytes().serialize(to)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(from: D) -> Result<PathBuf, D::Error> {
        Ok(PathBuf::from(OsString::from_vec(Vec::deserialize(from)?)))
    }
}
