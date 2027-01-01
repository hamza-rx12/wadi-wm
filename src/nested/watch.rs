//! Notices when a file of the configuration is saved. The kernel reports it, so
//! nothing runs while no file changes.
//!
//! Editors replace files, so this watches folders for names and never the files
//! themselves. A folder that nothing in it can matter for is only watched for its
//! own end.
use super::{
    Host, Management,
    wm::{Input, Restart},
};
use rustix::{
    fs::inotify::{self, CreateFlags, ReadFlags, Reader, WatchFlags},
    io::Errno,
};
use smithay::reexports::calloop::{
    Interest, LoopHandle, Mode, PostAction, RegistrationToken, generic::Generic,
};
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    ffi::OsString,
    fs, io,
    mem::MaybeUninit,
    path::{Component, Path, PathBuf},
    time::{Duration, Instant},
};

/// One save is several events, and some editors rename the file away first.
const PAUSE: Duration = Duration::from_millis(75);
const LONGEST: Duration = Duration::from_millis(500);
/// As many symbolic links in a row as Linux itself follows.
const LINKS: usize = 40;

pub(super) struct Watch {
    sources: LoopHandle<'static, Host>,
    files: Vec<PathBuf>,
    source: Option<RegistrationToken>,
    names: BTreeSet<(i32, OsString)>,
    folders: Folders,
    /// A folder ended, or events are missing.
    stale: bool,
    /// The first and the last event since the last check.
    changed: Option<(Instant, Instant)>,
    /// One of them was a file, not only a load.
    saved: bool,
    warned: bool,
}

/// The names that matter in each folder.
type Folders = BTreeMap<PathBuf, BTreeSet<OsString>>;

/// Everything whose change can lead to other content at this path.
fn trace(path: &Path, folders: &mut Folders) {
    let parts = |path: &Path| -> VecDeque<OsString> {
        path.components()
            .map(|c| c.as_os_str().to_owned())
            .collect()
    };
    let mut rest = parts(path);
    let mut folder = PathBuf::new();
    let mut links = 0;
    while let Some(part) = rest.pop_front() {
        match Path::new(&part).components().next() {
            Some(Component::RootDir) => folder = "/".into(),
            Some(Component::ParentDir) => {
                folder.pop();
            }
            Some(Component::Normal(_)) => {
                let next = folder.join(&part);
                let kind = fs::symlink_metadata(&next).map(|m| m.file_type());
                if kind.as_ref().is_ok_and(|k| k.is_dir()) {
                    folders.entry(next.clone()).or_default();
                    folder = next;
                    continue;
                }
                folders.entry(folder.clone()).or_default().insert(part);
                let Ok(target) = fs::read_link(&next) else {
                    return;
                };
                links += 1;
                if links > LINKS {
                    return;
                }
                for part in parts(&target).into_iter().rev() {
                    rest.push_front(part);
                }
            }
            _ => {}
        }
    }
}

impl Watch {
    pub fn new(sources: LoopHandle<'static, Host>) -> Self {
        Self {
            sources,
            files: Vec::new(),
            source: None,
            names: BTreeSet::new(),
            folders: Folders::new(),
            stale: false,
            changed: None,
            saved: false,
            warned: false,
        }
    }

    /// Watch these from now on. None of them ends it.
    pub fn set(&mut self, files: Vec<PathBuf>) {
        if self.files == files {
            return;
        }
        self.files = files;
        self.watch();
        if !self.files.is_empty() {
            // One can have changed since it was read.
            self.touch();
        }
    }

    fn touch(&mut self) {
        let now = Instant::now();
        let first = self.changed.map_or(now, |(first, _)| first);
        self.changed = Some((first, now));
    }

    /// What was loaded does not work. Only a file that changes can be the fix,
    /// not the check that follows each load.
    pub fn expect_fix(&mut self) {
        if !self.saved {
            self.changed = None;
        }
    }

    /// What changed until now needs no look any more. Returns whether a file was
    /// saved.
    pub fn forget(&mut self) -> bool {
        self.changed = None;
        // A folder can be another one since.
        self.watch();
        std::mem::take(&mut self.saved)
    }

    fn timeout(&self) -> Option<Duration> {
        self.changed.map(|(first, last)| {
            (last + PAUSE)
                .min(first + LONGEST)
                .saturating_duration_since(Instant::now())
        })
    }

    /// Start over if folders or links are others now.
    fn watch(&mut self) {
        let mut folders = Folders::new();
        for file in &self.files {
            trace(file, &mut folders);
        }
        if !std::mem::take(&mut self.stale) && folders == self.folders {
            return;
        }
        self.folders = folders;
        if let Some(source) = self.source.take() {
            self.sources.remove(source);
        }
        self.names.clear();
        if self.files.is_empty() {
            return;
        }
        if let Err(error) = self.start()
            && !std::mem::replace(&mut self.warned, true)
        {
            diagnostic!(
                "wadi-nested: cannot notice saved configuration files, so reload by hand: {error}"
            );
        }
    }

    fn start(&mut self) -> io::Result<()> {
        let queue = inotify::init(CreateFlags::NONBLOCK | CreateFlags::CLOEXEC)?;
        let own = WatchFlags::DELETE_SELF | WatchFlags::MOVE_SELF | WatchFlags::ONLYDIR;
        // ATTRIB is for permissions.
        let inside = WatchFlags::CLOSE_WRITE
            | WatchFlags::ATTRIB
            | WatchFlags::CREATE
            | WatchFlags::DELETE
            | WatchFlags::MOVED_FROM
            | WatchFlags::MOVED_TO;
        for (folder, names) in &self.folders {
            let flags = if names.is_empty() { own } else { own | inside };
            match inotify::add_watch(&queue, folder, flags | WatchFlags::MASK_ADD) {
                Ok(id) => self
                    .names
                    .extend(names.iter().map(|name| (id, name.clone()))),
                // Gone again, or never readable. The load says so if it matters.
                Err(Errno::NOENT | Errno::ACCESS | Errno::NOTDIR) => {}
                Err(error) => return Err(error.into()),
            }
        }
        let events = Generic::new(queue, Interest::READ, Mode::Level);
        let source = self
            .sources
            .insert_source(events, |_, queue, host| {
                if host.watch.read(&**queue)? {
                    host.watch.saved = true;
                    host.watch.touch();
                }
                Ok(PostAction::Continue)
            })
            .map_err(|e| io::Error::other(e.to_string()))?;
        self.source = Some(source);
        Ok(())
    }

    /// Whether anything that matters happened.
    fn read(&mut self, queue: impl std::os::fd::AsFd) -> io::Result<bool> {
        use std::os::unix::ffi::OsStrExt;
        let mut buffer = [MaybeUninit::uninit(); 4096];
        let mut events = Reader::new(queue, &mut buffer);
        let mut matters = false;
        loop {
            let event = match events.next() {
                Ok(event) => event,
                Err(Errno::AGAIN) => return Ok(matters),
                Err(Errno::INTR) => continue,
                Err(error) => return Err(error.into()),
            };
            let own = ReadFlags::DELETE_SELF | ReadFlags::MOVE_SELF | ReadFlags::QUEUE_OVERFLOW;
            self.stale |= event.events().intersects(own);
            matters |= self.stale
                || event.file_name().is_some_and(|name| {
                    let name = std::ffi::OsStr::from_bytes(name.to_bytes());
                    self.names.contains(&(event.wd(), name.to_owned()))
                });
        }
    }
}

impl Host {
    /// A save waits while the window manager is busy or being replaced. One that
    /// never answers would take it along, and the next one can be the defaults.
    /// The answer or the replacement wakes the host.
    pub(super) fn watch_timeout(&self) -> Option<Duration> {
        let replacing = matches!(self.management, Management::Replacing(_));
        let free = !replacing && !self.engine.busy();
        self.watch.timeout().filter(|_| free)
    }

    /// Show the mistake of the last load, or that there is none any more.
    /// Returns whether there is one.
    pub(super) fn apply_report(&mut self) -> bool {
        let Some(mut report) = self.engine.report.take() else {
            return false;
        };
        self.watch.set(report.paths());
        self.show_fault(report.fault.as_ref(), report.defaults);
        report.fault.is_some()
    }

    /// The engine compares the content, since a save can leave it as it was.
    pub(super) fn apply_watch(&mut self) {
        self.move_panel();
        self.apply_report();
        if self.watch_timeout().is_some_and(|wait| wait.is_zero()) {
            self.watch.forget();
            if self.managed() {
                self.dispatch(Input::Saved);
            } else if self.gave_up {
                // It can be the fix, so start again with the user's files.
                self.engine.try_configuration();
                self.replace_manager(Restart::Same);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    fn traced(path: &Path, below: &Path) -> Vec<(String, Vec<String>)> {
        let mut folders = Folders::new();
        trace(path, &mut folders);
        folders
            .into_iter()
            .filter_map(|(folder, names)| {
                let folder = folder.strip_prefix(below).ok()?.to_str()?.to_owned();
                let names = names.into_iter().map(|n| n.into_string().unwrap());
                Some((folder, names.collect()))
            })
            .collect()
    }

    fn at(folder: &str, names: &[&str]) -> (String, Vec<String>) {
        (folder.into(), names.iter().map(|n| (*n).into()).collect())
    }

    #[test]
    fn names_are_watched_where_they_can_change() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        fs::create_dir_all(root.join("dots/wadi/setups")).unwrap();
        fs::write(root.join("dots/wadi/init.lua"), "").unwrap();
        let there = root.join("dots/wadi");
        assert_eq!(
            traced(&there.join("init.lua"), &root),
            [at("", &[]), at("dots", &[]), at("dots/wadi", &["init.lua"])]
        );
        // The nearest folder shows when a missing one appears.
        assert_eq!(
            traced(&there.join("setups/mine/init.lua"), &there),
            [at("", &[]), at("setups", &["mine"])]
        );
        // Both the link and what it leads to can change.
        fs::create_dir(root.join("config")).unwrap();
        symlink("../dots/wadi", root.join("config/wadi")).unwrap();
        assert_eq!(
            traced(&root.join("config/wadi/init.lua"), &root),
            [
                at("", &[]),
                at("config", &["wadi"]),
                at("dots", &[]),
                at("dots/wadi", &["init.lua"])
            ]
        );
        symlink("loop", root.join("loop")).unwrap();
        assert_eq!(traced(&root.join("loop/x"), &root), [at("", &["loop"])]);
    }
}
