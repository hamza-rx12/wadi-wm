//! Exercise CLI failures in isolated processes. A regression in a Lua
//! instruction limit must fail the suite, never monopolize the test runner.
use std::{
    fs,
    os::unix::fs::DirBuilderExt,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

#[test]
fn unwritable_streams_report_failure_without_panicking() {
    let full = || {
        fs::OpenOptions::new()
            .write(true)
            .open("/dev/full")
            .unwrap()
    };
    for arg in ["--unknown", "--version", "--help", "--check-config"] {
        let status = Command::new(env!("CARGO_BIN_EXE_wadi"))
            .env_clear()
            .arg(arg)
            .stdout(full())
            .stderr(full())
            .status()
            .unwrap();
        assert_eq!(status.code(), Some(1), "{arg}");
    }
}

#[test]
fn config_check_survives_protected_loops_and_finalizers() {
    let dir = std::env::temp_dir().join(format!("wadi-config-test-{}", std::process::id()));
    fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
    let file = dir.join("init.lua");
    for (source, message) in [
        (
            "while true do pcall(function() while true do end end) end",
            "budget",
        ),
        (
            "xpcall(function() error('bad') end, function() while true do end end)",
            "budget",
        ),
        (
            "xpcall(function() while true do end end, function() while true do end end)",
            "budget",
        ),
        (
            "setmetatable({}, {__gc=function() while true do end end})",
            "__gc",
        ),
        (
            "local a <close> = setmetatable({}, {__close=function() while true do end end}) while true do end",
            "__close",
        ),
        (
            "local mt={} local t=setmetatable({},mt) mt.__close=function() while true do end end local x <close> = t while true do end",
            "non-closable",
        ),
        (
            "local t=setmetatable({},{}) getmetatable(t).__close=function() while true do end end local x <close> = t while true do end",
            "non-closable",
        ),
        (
            "getmetatable('').__close=function() while true do end end local x <close> = 'test' while true do end",
            "non-closable",
        ),
        ("string.rep('a', 30000000)", "memory"),
    ] {
        fs::write(&file, source).unwrap();
        let mut child = Command::new(env!("CARGO_BIN_EXE_wadi"))
            .env_clear()
            .arg("--check-config")
            .arg(&file)
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let start = Instant::now();
        while child.try_wait().unwrap().is_none() {
            if start.elapsed() >= Duration::from_secs(3) {
                let _ = child.kill();
                let _ = child.wait();
                panic!("config check hung on {source}");
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let output = child.wait_with_output().unwrap();
        let error = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(1), "{source}: {error}");
        assert!(error.contains(message), "{source}: {error}");
    }
    fs::remove_file(file).unwrap();
    fs::remove_dir(dir).unwrap();
}
