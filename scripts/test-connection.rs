//! The test clients never call connect_to_env. Only accept a socket inside
//! the headless harness's temporary directory.
use std::{env, error::Error, os::unix::net::UnixStream, path::PathBuf};
use wayland_client::Connection;

pub fn private_connection() -> Result<Connection, Box<dyn Error>> {
    let socket =
        PathBuf::from(env::var_os("WADI_TEST_SOCKET").ok_or("start it from a private test session")?)
            .canonicalize()?;
    let root = socket.parent().ok_or("invalid test socket")?;
    if env::var("WLR_BACKENDS")?.as_str() != "headless"
        || root.parent() != Some(std::path::Path::new("/tmp"))
        || !root
            .file_name()
            .is_some_and(|n| n.as_encoded_bytes().starts_with(b"wadi-"))
        || !socket
            .file_name()
            .is_some_and(|s| s == "wayland-0" || s == "wayland-1")
    {
        return Err("expected a private test socket".into());
    }
    Ok(Connection::from_socket(UnixStream::connect(socket)?)?)
}
