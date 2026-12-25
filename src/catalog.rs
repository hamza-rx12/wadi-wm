//! List plugins and setups, and copy one to make it yours.
use crate::config;
use std::{
    collections::BTreeMap,
    error::Error,
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
};

type Result<T> = std::result::Result<T, Box<dyn Error>>;

#[derive(Clone, Copy)]
pub enum Kind {
    Plugin,
    Setup,
}

impl Kind {
    fn folder(self) -> &'static str {
        match self {
            Self::Plugin => "plugins",
            Self::Setup => "setups",
        }
    }
    fn name(self) -> &'static str {
        match self {
            Self::Plugin => "plugin",
            Self::Setup => "setup",
        }
    }
}

fn mine() -> Result<PathBuf> {
    let file = config::path().ok_or("no home folder for ~/.config/wadi")?;
    Ok(file.parent().ok_or("no configuration folder")?.to_owned())
}

/// Names in one folder. A missing folder has none.
fn names(dir: &Path) -> io::Result<Vec<String>> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    let mut names = Vec::new();
    for entry in entries {
        let entry = entry?;
        if let Ok(name) = entry.file_name().into_string()
            && config::setup::valid(&name)
            && entry.path().join("init.lua").is_file()
        {
            names.push(name);
        }
    }
    Ok(names)
}

pub fn list() -> Result<()> {
    let mut out = io::stdout().lock();
    let mut dirs = vec![mine()?];
    dirs.extend(config::shared_dirs());
    for kind in [Kind::Setup, Kind::Plugin] {
        let mut found: BTreeMap<String, Vec<PathBuf>> = BTreeMap::new();
        for dir in &dirs {
            let dir = dir.join(kind.folder());
            for name in names(&dir)? {
                found.entry(name.clone()).or_default().push(dir.join(name));
            }
        }
        writeln!(out, "{}:", kind.folder())?;
        if matches!(kind, Kind::Plugin) {
            for name in config::BUILT_IN {
                writeln!(out, "  {name:<16} built in")?;
            }
        }
        for (name, places) in found {
            let hides = if places.len() > 1 {
                ", used instead of the shipped one"
            } else {
                ""
            };
            writeln!(out, "  {name:<16} {}{hides}", places[0].display())?;
        }
    }
    Ok(())
}

/// Copy regular files and folders. A link to a file becomes a file, since the
/// copy must stand on its own. A link to a folder could lead back here.
fn copy_folder(from: &Path, to: &Path) -> Result<()> {
    let at = |path: &Path, e: io::Error| format!("{}: {e}", path.display());
    fs::create_dir(to).map_err(|e| at(to, e))?;
    for entry in fs::read_dir(from).map_err(|e| at(from, e))? {
        let entry = entry.map_err(|e| at(from, e))?;
        let (path, target) = (entry.path(), to.join(entry.file_name()));
        if entry.file_type().map_err(|e| at(&path, e))?.is_dir() {
            copy_folder(&path, &target)?;
            continue;
        }
        if !fs::metadata(&path).map_err(|e| at(&path, e))?.is_file() {
            return Err(format!("{}: not a file or folder", path.display()).into());
        }
        let mut source = fs::File::open(&path).map_err(|e| at(&path, e))?;
        // A new file is yours to edit, even if the shipped one is not.
        fs::File::create_new(&target)
            .and_then(|mut file| io::copy(&mut source, &mut file))
            .map_err(|e| at(&target, e))?;
    }
    Ok(())
}

pub fn copy(kind: Kind, from: &str, name: &str) -> Result<()> {
    let what = kind.name();
    if let Some(bad) = [from, name].iter().find(|n| !config::setup::valid(n)) {
        return Err(format!("invalid {what} name {bad:?} (use letters, digits, - and _)").into());
    }
    if matches!(kind, Kind::Plugin) {
        if config::BUILT_IN.contains(&from) {
            return Err(format!("{from} is part of the program and has no files to copy").into());
        }
        if config::BUILT_IN.contains(&name) {
            return Err(format!("{name} is the name of a built-in plugin").into());
        }
    }
    let mine = mine()?;
    // The same one that wadi --list shows.
    let mut dirs = vec![mine.clone()];
    dirs.extend(config::shared_dirs());
    let source = config::find(&dirs, kind.folder(), from)
        .ok_or_else(|| format!("{what} {from:?} not found, wadi --list shows all of them"))?;
    let source = source.parent().ok_or("missing folder")?;
    let folder = mine.join(kind.folder());
    fs::create_dir_all(&folder)?;
    let target = folder.join(name);
    if target.symlink_metadata().is_ok() {
        return Err(format!("{} already exists", target.display()).into());
    }
    // Complete or not there at all. No plugin or setup can have this name.
    let part = folder.join(format!(".{name}.{}", std::process::id()));
    let done = copy_folder(source, &part)
        .and_then(|()| fs::rename(&part, &target).map_err(|e| e.to_string().into()));
    if let Err(e) = done {
        let _ = fs::remove_dir_all(&part);
        return Err(e);
    }
    writeln!(
        io::stdout().lock(),
        "copied {} to {}",
        source.display(),
        target.display()
    )?;
    Ok(())
}
