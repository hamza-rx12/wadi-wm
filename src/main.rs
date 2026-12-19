mod river;

use std::{env, error::Error, process::ExitCode};

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("wadi: {error}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), Box<dyn Error>> {
    let mut args = env::args_os().skip(1);
    let arg = args.next();
    if args.next().is_some() {
        return Err("expected a single option, see wadi --help".into());
    }
    match arg.as_deref().and_then(|s| s.to_str()) {
        Some("--version" | "-V") => println!("wadi {}", env!("CARGO_PKG_VERSION")),
        Some("--help" | "-h") => println!(
            "Usage: wadi [--probe | --version | --help]\n  --probe   Check River protocols without taking control"
        ),
        Some("--probe") => river::run(true)?,
        None if arg.is_none() => river::run(false)?,
        _ => return Err("unknown option, see wadi --help".into()),
    }
    Ok(())
}
