//! Preserve an observed lock across manager replacement. River 0.5.2
//! can consume the initial lock notification while no manager is bound.
use rustix::{net, process};
use std::{
    env,
    ffi::OsStr,
    fs, io,
    os::{
        fd::AsFd,
        unix::{
            ffi::OsStrExt,
            fs::{DirBuilderExt, FileTypeExt, MetadataExt},
        },
    },
    path::{Path, PathBuf},
};

/// An empty directory survives a crash and can be created atomically.
/// Never clear it on shutdown. Only River can report an unlock.
pub(super) struct LockMarker(PathBuf);

impl LockMarker {
    pub fn new(connection: impl AsFd) -> io::Result<Self> {
        let runtime = env::var_os("XDG_RUNTIME_DIR")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .ok_or_else(|| io::Error::other("need an absolute XDG_RUNTIME_DIR"))?;
        let dir = fs::metadata(&runtime)?;
        if !dir.is_dir() || dir.uid() != process::geteuid().as_raw() || dir.mode() & 0o077 != 0 {
            return Err(io::Error::other("XDG_RUNTIME_DIR must be private"));
        }

        // WAYLAND_DISPLAY can be reused by another compositor. Use the
        // identity of the actual listening socket, including nested River.
        let peer = net::getpeername(connection)?
            .and_then(|addr| net::SocketAddrUnix::try_from(addr).ok())
            .ok_or_else(|| io::Error::other("missing Wayland peer address"))?;
        let socket = peer
            .path_bytes()
            .map(OsStr::from_bytes)
            .map(Path::new)
            .filter(|p| p.is_absolute())
            .ok_or_else(|| io::Error::other("Wayland socket has no absolute path"))?;
        let meta = fs::metadata(socket)?;
        if !meta.file_type().is_socket() {
            return Err(io::Error::other("Wayland peer path is no longer a socket"));
        }
        Ok(Self(runtime.join(format!(
            "wadi-{}-{}.locked",
            meta.dev(),
            meta.ino()
        ))))
    }

    pub fn present(&self) -> bool {
        match fs::symlink_metadata(&self.0) {
            Ok(_) => true,
            Err(e) if e.kind() == io::ErrorKind::NotFound => false,
            Err(e) => {
                diagnostic!("wadi: could not check session lock marker: {e}");
                true
            }
        }
    }

    pub fn record(&self, locked: bool) {
        let result = if locked {
            fs::DirBuilder::new().mode(0o700).create(&self.0)
        } else {
            fs::remove_dir(&self.0)
        };
        if let Err(e) = result {
            match (locked, e.kind()) {
                (true, io::ErrorKind::AlreadyExists) | (false, io::ErrorKind::NotFound) => {}
                _ => diagnostic!("wadi: could not update {}: {e}", self.0.display()),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lock_survives_a_restart_until_explicit_unlock() {
        let root = env::temp_dir().join(format!("wadi-lock-test-{}", std::process::id()));
        fs::DirBuilder::new().mode(0o700).create(&root).unwrap();
        let marker = LockMarker(root.join("display-a"));
        assert!(!marker.present());
        marker.record(true);
        marker.record(true);
        drop(marker);

        let replacement = LockMarker(root.join("display-a"));
        assert!(replacement.present());
        assert!(!LockMarker(root.join("display-b")).present());
        replacement.record(false);
        replacement.record(false);
        assert!(!replacement.present());
        fs::remove_dir(root).unwrap();
    }
}
