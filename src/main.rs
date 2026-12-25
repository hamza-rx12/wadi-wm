#![forbid(unsafe_code)]
// A closed log pipe or a full disk must not bring down the desktop.
macro_rules! diagnostic {
    ($($arg:tt)*) => {{
        use std::io::Write as _;
        let _ = writeln!(std::io::stderr().lock(), $($arg)*);
    }};
}

mod active;
mod catalog;
mod config;
#[path = "../examples/floating_rust/mod.rs"]
mod floating_rust;
mod input;
mod launch;
mod river;

use std::{
    env,
    error::Error,
    io::{self, Write},
    path::Path,
    process::ExitCode,
};

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            diagnostic!("wadi: {error}");
            ExitCode::FAILURE
        }
    }
}

const HELP: &str = "Usage: wadi [--list | --copy-setup NAME NEW | --copy-plugin NAME NEW]
       wadi [--config FILE | --check-config [FILE] | --luals POLICY | --probe | --version | --help]
  --config FILE          Use this Lua script for startup and reload
  --check-config [FILE]  Validate a script without a Wayland connection
  --luals POLICY         Print LuaLS types for scrolling, floating_rust or a Lua policy file
  --list                 Show every setup and plugin, yours and the shipped ones
  --copy-setup NAME NEW  Copy a setup to ~/.config/wadi/setups/NEW
  --copy-plugin NAME NEW Copy a plugin to ~/.config/wadi/plugins/NEW
  --probe                Check River protocols without taking control";

fn run() -> Result<(), Box<dyn Error>> {
    let mut args = env::args_os().skip(1);
    let Some(arg) = args.next() else {
        return river::run(None);
    };
    let file = args.next();
    let kind = match arg.to_str() {
        Some("--copy-setup") => Some(catalog::Kind::Setup),
        Some("--copy-plugin") => Some(catalog::Kind::Plugin),
        _ => None,
    };
    if let Some(kind) = kind {
        let name = args.next();
        let names = file
            .as_ref()
            .and_then(|f| f.to_str())
            .zip(name.as_ref().and_then(|n| n.to_str()));
        let (Some((from, name)), None) = (names, args.next()) else {
            return Err("expected the name to copy and a new name".into());
        };
        return catalog::copy(kind, from, name);
    }
    if args.next().is_some() {
        return Err("too many arguments, see wadi --help".into());
    }
    match (arg.to_str(), file.as_deref().map(Path::new)) {
        (Some("--config"), Some(path)) => river::run(Some(path))?,
        (Some("--config"), None) => return Err("expected --config FILE".into()),
        (Some("--check-config"), path) => {
            let config = config::Config::load(path)?;
            writeln!(
                io::stdout().lock(),
                "configuration valid ({} bindings)",
                config.keys.len()
            )?;
            // A shortcut must not lead to a setup that cannot load.
            let mut broken = false;
            let mut seen = config.reachable.clone();
            let mut waiting: Vec<String> = seen.iter().cloned().collect();
            while let Some(name) = waiting.pop() {
                match config.next(path, Some(name.clone())) {
                    Ok(next) => {
                        writeln!(io::stdout().lock(), "setup {name} valid")?;
                        // It can lead to further ones.
                        for name in next.reachable {
                            if seen.insert(name.clone()) {
                                waiting.push(name);
                            }
                        }
                    }
                    Err(error) => {
                        diagnostic!("setup {name}: {error}");
                        broken = true;
                    }
                }
            }
            if broken {
                return Err("a setup in reach of a shortcut is broken".into());
            }
        }
        (Some("--luals"), Some(policy)) => {
            let types = config::luals::generate(policy)?;
            io::stdout().lock().write_all(types.as_bytes())?;
        }
        (Some("--luals"), None) => return Err("expected --luals POLICY".into()),
        (Some("--version" | "-V"), None) => {
            writeln!(io::stdout().lock(), "wadi {}", env!("CARGO_PKG_VERSION"))?
        }
        (Some("--help" | "-h"), None) => writeln!(io::stdout().lock(), "{HELP}")?,
        (Some("--list"), None) => catalog::list()?,
        (Some("--probe"), None) => river::probe()?,
        _ => return Err("invalid arguments, see wadi --help".into()),
    }
    Ok(())
}
