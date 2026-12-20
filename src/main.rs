// A closed log pipe or a full disk must not bring down the desktop.
macro_rules! diagnostic {
    ($($arg:tt)*) => {{
        use std::io::Write as _;
        let _ = writeln!(std::io::stderr().lock(), $($arg)*);
    }};
}

mod config;
mod input;
mod river;

use std::{
    env,
    error::Error,
    io::{self, Write},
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

fn run() -> Result<(), Box<dyn Error>> {
    let mut args = env::args_os().skip(1);
    let arg = args.next();
    if arg.as_deref() == Some(std::ffi::OsStr::new("--check-config")) {
        let path = args.next().map(std::path::PathBuf::from);
        if args.next().is_some() {
            return Err("expected --check-config [FILE]".into());
        }
        let config = if let Some(path) = path {
            config::Config::read(&path)
                .map_err(|e| format!("{}: {e}", path.display()))?
                .ok_or_else(|| format!("{} not found", path.display()))?
        } else {
            config::Config::load()?
        };
        writeln!(
            io::stdout().lock(),
            "configuration valid ({} bindings)",
            config.keys.len()
        )?;
        return Ok(());
    }
    if args.next().is_some() {
        return Err("expected a single option, see wadi --help".into());
    }
    match arg.as_deref().and_then(|s| s.to_str()) {
        Some("--version" | "-V") => {
            writeln!(io::stdout().lock(), "wadi {}", env!("CARGO_PKG_VERSION"))?
        }
        Some("--help" | "-h") => writeln!(
            io::stdout().lock(),
            "Usage: wadi [--check-config [FILE] | --probe | --version | --help]\n  --probe   Check River protocols without taking control"
        )?,
        Some("--probe") => river::run(true)?,
        None if arg.is_none() => river::run(false)?,
        _ => return Err("unknown option, see wadi --help".into()),
    }
    Ok(())
}
