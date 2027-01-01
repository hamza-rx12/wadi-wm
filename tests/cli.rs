//! Exercise CLI failures in isolated processes. A regression in a Lua
//! instruction limit must fail the suite, never monopolize the test runner.
use std::{
    fs,
    os::unix::fs::DirBuilderExt,
    path::Path,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

#[test]
fn a_named_config_is_checked_and_other_arguments_are_refused() {
    let dir = std::env::temp_dir().join(format!("wadi-source-{}", std::process::id()));
    fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_wadi"))
            .current_dir(&dir)
            .env_clear()
            .args(args)
            .output()
            .unwrap()
    };
    fs::write(dir.join("bad.lua"), "error('invalid profile')").unwrap();
    for (args, message) in [
        (
            vec!["--check-config", "missing.lua"],
            "missing.lua not found",
        ),
        (vec!["--check-config", "bad.lua"], "invalid profile"),
        (vec!["--config", "bad.lua"], "invalid arguments"),
        (vec!["--version", "bad.lua"], "invalid arguments"),
        (vec!["--check-config", "a", "b"], "too many arguments"),
    ] {
        let output = run(&args);
        let error = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(1), "{args:?}: {error}");
        assert!(error.contains(message), "{args:?}: {error}");
    }
    fs::write(dir.join("good.lua"), "require('wadi').layout {margin=1}").unwrap();
    assert!(run(&["--check-config", "good.lua"]).status.success());
    let help = run(&["--help"]);
    assert!(help.status.success() && help.stdout.starts_with(b"Usage: wadi"));
    assert_eq!(run(&[]), help, "without arguments");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn checking_a_config_also_loads_every_setup_a_shortcut_can_reach() {
    let dir = std::env::temp_dir().join(format!("wadi-reach-{}", std::process::id()));
    for name in ["one", "two", "three"] {
        fs::create_dir_all(dir.join("setups").join(name)).unwrap();
        fs::write(dir.join("setups").join(name).join("init.lua"), "").unwrap();
    }
    fs::write(
        dir.join("init.lua"),
        "local w = require('wadi') w.setup('one') w.bind('F2', w.switch_setup('two'))",
    )
    .unwrap();
    let check = || {
        let output = Command::new(env!("CARGO_BIN_EXE_wadi"))
            .env_clear()
            .args(["--check-config".as_ref(), dir.join("init.lua").as_os_str()])
            .output()
            .unwrap();
        (
            output.status.success(),
            String::from_utf8(output.stdout).unwrap(),
            String::from_utf8(output.stderr).unwrap(),
        )
    };
    let (ok, said, _) = check();
    assert!(ok && said.contains("setup two valid"), "{said}");
    // Only the second setup leads to the third.
    fs::write(
        dir.join("setups/two/init.lua"),
        "require('wadi').switch_setup('three')",
    )
    .unwrap();
    fs::write(dir.join("setups/three/init.lua"), "broken(").unwrap();
    let (ok, _, error) = check();
    assert!(!ok && error.contains("setups/three/init.lua:1"), "{error}");
    fs::remove_dir_all(dir).unwrap();
}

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

fn check_config(file: &Path, source: &str, error_message: Option<&str>) {
    fs::write(file, source).unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_wadi"))
        .current_dir(file.parent().unwrap())
        .env_clear()
        .arg("--check-config")
        .arg(file)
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
    if let Some(message) = error_message {
        assert_eq!(output.status.code(), Some(1), "{source}: {error}");
        assert!(error.contains(message), "{source}: {error}");
    } else {
        assert!(output.status.success(), "{source}: {error}");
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
        check_config(&file, source, Some(message));
    }
    fs::remove_file(file).unwrap();
    fs::remove_dir(dir).unwrap();
}

#[test]
fn module_loading_checks_files_and_preserves_require_semantics() {
    use rustix::fs::{CWD, Mode, mkfifoat};

    let dir = std::env::temp_dir().join(format!("wadi-modules-{}", std::process::id()));
    fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
    let file = dir.join("init.lua");
    let pipe = dir.join("pipe.lua");
    mkfifoat(CWD, &pipe, Mode::RUSR | Mode::WUSR).unwrap();
    for source in [
        "require('pipe')",
        "assert(loadfile('pipe.lua'))",
        "dofile('pipe.lua')",
        "require('wadi').lua('pipe.lua')",
        "assert(package.searchpath('pipe',package.path))",
    ] {
        check_config(&file, source, Some("expected a regular file"));
    }
    let nested = dir.join("helpers/keys");
    fs::create_dir_all(&nested).unwrap();
    let module = nested.join("init.lua");
    fs::write(&module, "local name,file=... return {name=name,file=file}").unwrap();
    fs::write(dir.join("extra.lua"), "return x, 2").unwrap();
    check_config(
        &file,
        r#"
        local keys, path = require("helpers.keys")
        assert(keys.name == "helpers.keys" and keys.file == path)
        assert(path == package.searchpath("helpers-keys", package.path, "-"))
        assert(keys == require("helpers.keys"))
        package.preload["demo"] = function() return 42 end
        assert(require("demo") == 42)
        local loader = assert(loadfile("extra.lua", "t", {x=1}))
        local a, b = loader()
        assert(a == 1 and b == 2)
        x = 3
        a, b = dofile("extra.lua")
        assert(a == 3 and b == 2)
        assert(not loadfile())
        assert(not loadfile("extra.lua", "b"))
    "#,
        None,
    );
    check_config(
        &file,
        "require('no_such_module')",
        Some("module \"no_such_module\" not found"),
    );
    fs::write(&module, "local x = ").unwrap();
    check_config(&file, "require('helpers.keys')", Some("keys/init.lua:1"));
    fs::write(&module, vec![b' '; 1024 * 1024 + 1]).unwrap();
    check_config(&file, "require('helpers.keys')", Some("exceeds 1 MiB"));
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn policy_selection_validates_evaluated_config() {
    let dir = std::env::temp_dir().join(format!("wadi-policies-{}", std::process::id()));
    fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
    let file = dir.join("init.lua");
    let module = dir.join("plugins/floating");
    fs::create_dir_all(&module).unwrap();
    fs::write(
        module.join("init.lua"),
        include_str!("../share/wadi/plugins/floating/init.lua"),
    )
    .unwrap();
    for id in ["floating_rust", "floating"] {
        let prefix = format!("local w=require('wadi'); local wm=w.plugin('{id}'); w.use(wm); ");
        for (source, error) in [
            ("wm.snap_distance=12", None),
            ("wm.columns=3", Some(" has no option \"columns\"")),
            (
                "wm.snap_distnace=2",
                Some(" has no option \"snap_distnace\""),
            ),
            (
                "wm['snap_'..'distnace']=2",
                Some(" has no option \"snap_distnace\""),
            ),
            (
                "wm.snap_distance='12'",
                Some(".snap_distance expected integer"),
            ),
            ("wm.snap_distance=-1", Some(".snap_distance expected")),
            ("wm.id='scrolling'", Some(" has no option \"id\"")),
            ("w.action('stack_left')", Some(" unsupported action")),
            (
                "w.bind('Super+M',w.stack_left)",
                Some(" unsupported scrolling action"),
            ),
            (
                "w.layout{column_width_px=200}",
                Some(" does not support scrolling"),
            ),
            (
                "w.mouse{focus_follows_mouse=true}",
                Some("mouse.focus_follows_mouse is not supported yet"),
            ),
            (
                "w.appearance{blur=true}",
                Some("appearance.blur is not an option, use blur_size"),
            ),
        ] {
            let message = error.map(|reason| {
                if reason.starts_with("appearance.") || reason.starts_with("mouse.") {
                    reason.to_owned()
                } else {
                    format!("{id}{reason}")
                }
            });
            check_config(&file, &format!("{prefix}{source}"), message.as_deref());
        }
        check_config(
            &file,
            &format!("require('wadi').use({{id='{id}'}})"),
            Some("expects a policy factory result"),
        );
        check_config(
            &file,
            &format!(
                "local f=require('wadi').plugin; local a,b=f('{id}'),f('{id}'); a.snap_distance=-1; assert(b.snap_distance==nil); require('wadi').use(b)"
            ),
            None,
        );
    }
    check_config(&file, "require('wadi.wm.missing')", Some("wadi.wm.missing"));
    check_config(
        &file,
        "local f=require('wadi.wm.scrolling'); local t=f.new(); t.gaps=20; require('wadi').use(t)",
        None,
    );
    fs::remove_dir_all(dir).unwrap();
}

/// Runs with a home and an installed folder of its own.
fn installed(dir: &Path, args: &[&str]) -> (bool, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_wadi"))
        .env_clear()
        .env("XDG_CONFIG_HOME", dir.join("config"))
        .env(
            "XDG_DATA_DIRS",
            format!("relative:{}", dir.join("data").display()),
        )
        .args(args)
        .output()
        .unwrap();
    let text = [output.stdout, output.stderr].concat();
    (output.status.success(), String::from_utf8(text).unwrap())
}

#[test]
fn shipped_files_are_found_listed_and_copied_without_replacing_yours() {
    let dir = std::env::temp_dir().join(format!("wadi-shipped-{}", std::process::id()));
    let write = |name: &str, text: &str| {
        let path = dir.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    };
    let plugin = include_str!("../share/wadi/plugins/floating/init.lua");
    write("data/wadi/plugins/floating/init.lua", plugin);
    write(
        "data/wadi/setups/one/init.lua",
        "local w = require('wadi') w.use(w.plugin('floating')) require('keys')",
    );
    write("data/wadi/setups/one/keys.lua", "");
    write("config/wadi/init.lua", "require('wadi').setup('one')");
    let run = |args: &[&str]| installed(&dir, args);
    let check = || run(&["--check-config"]);
    let (ok, said) = check();
    assert!(ok, "{said}");

    let (ok, said) = run(&["--copy-setup", "one", "mine"]);
    assert!(ok, "{said}");
    assert!(dir.join("config/wadi/setups/mine/keys.lua").is_file());
    let (ok, said) = run(&["--copy-setup", "one", "mine"]);
    assert!(!ok && said.contains("exists"), "{said}");
    let (ok, said) = run(&["--copy-plugin", "floating", "mine"]);
    assert!(ok, "{said}");
    for (args, message) in [
        (["--copy-setup", "none", "new"], "not found"),
        (["--copy-setup", "one", "../new"], "invalid setup name"),
        (["--copy-plugin", "scrolling", "new"], "part of the program"),
        (["--copy-plugin", "floating", "scrolling"], "built-in"),
        (["--copy-plugin", "floating", ""], "invalid plugin name"),
    ] {
        let (ok, said) = run(&args);
        assert!(!ok && said.contains(message), "{args:?}: {said}");
    }
    write("config/wadi/init.lua", "require('wadi').setup('mine')");
    assert!(check().0);

    // A copy that fails leaves nothing behind and names the bad file.
    let bad = dir.join("config/wadi/setups/mine/broken");
    for to in ["nowhere", "..", "/dev/null"] {
        std::os::unix::fs::symlink(to, &bad).unwrap();
        let (ok, said) = run(&["--copy-setup", "mine", "third"]);
        assert!(!ok && said.contains("mine/broken"), "{said}");
        let left = fs::read_dir(dir.join("config/wadi/setups"))
            .unwrap()
            .count();
        assert_eq!(left, 1);
        fs::remove_file(&bad).unwrap();
    }
    // A mistake that only shows at the end still names the shipped file.
    write(
        "config/wadi/init.lua",
        "local w = require('wadi') w.setup('one') w.rule { app_id = 'x', floating = true }",
    );
    let said = check().1;
    assert!(said.contains("data/wadi/setups/one/init.lua: "), "{said}");

    // Yours wins over a shipped one, so an update cannot take its place.
    write("config/wadi/setups/one/init.lua", "error('yours')");
    write("config/wadi/init.lua", "require('wadi').setup('one')");
    assert!(check().1.contains("yours"));
    let (ok, said) = run(&["--list"]);
    assert!(
        ok && said.contains("config/wadi/setups/one, used instead"),
        "{said}"
    );
    assert!(said.contains("data/wadi/plugins/floating\n"), "{said}");
    assert!(said.contains("scrolling        built in"), "{said}");

    assert!(run(&["--copy-setup", "one", "copy"]).0);
    let copied = fs::read_to_string(dir.join("config/wadi/setups/copy/init.lua")).unwrap();
    assert_eq!(copied, "error('yours')");

    // A plugin next to a setup beats both. A built-in name is an error.
    write(
        "config/wadi/setups/one/init.lua",
        "local w = require('wadi') w.use(w.plugin('floating'))",
    );
    write(
        "config/wadi/setups/one/plugins/floating/init.lua",
        "error('nearest')",
    );
    assert!(check().1.contains("nearest"));
    write(
        "config/wadi/init.lua",
        "local w=require('wadi') w.use(w.plugin('scrolling'))",
    );
    assert!(check().0);
    write("config/wadi/plugins/scrolling/init.lua", plugin);
    assert!(check().1.contains("rename its folder"));
    write("config/wadi/init.lua", "require('wadi').plugin('missing')");
    assert!(check().1.contains("plugin \"missing\" not found"));
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn every_shipped_setup_loads() {
    let share = Path::new(env!("CARGO_MANIFEST_DIR")).join("share");
    let dir = std::env::temp_dir().join(format!("wadi-ship-{}", std::process::id()));
    let mut count = 0;
    for entry in fs::read_dir(share.join("wadi/setups")).unwrap() {
        let name = entry.unwrap().file_name().into_string().unwrap();
        let file = dir.join("config/wadi/init.lua");
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(&file, format!("require('wadi').setup('{name}')")).unwrap();
        let output = Command::new(env!("CARGO_BIN_EXE_wadi"))
            .env_clear()
            .env("XDG_CONFIG_HOME", dir.join("config"))
            .env("XDG_DATA_DIRS", &share)
            .arg("--check-config")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{name}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        count += 1;
    }
    assert!(count >= 2);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn inspect_lua_policy_without_starting_handlers() {
    let dir = std::env::temp_dir().join(format!("wadi-schema-{}", std::process::id()));
    fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
    let file = dir.join("init.lua");
    let policy = dir.join("policy.lua");
    let select = "local w=require('wadi'); local p=w.lua('policy.lua'); w.use(p); w.action('flip')";
    let valid = "return {descriptor={id='test',version=1,actions={'flip'}},initialize=error,update=error,propose=error}";
    fs::write(&policy, valid).unwrap();
    check_config(&file, select, None);
    for (from, to, message) in [
        ("version=1", "version=2", "schema version"),
        ("version=1", "version=1.0", "integer version"),
        ("'test'", "'scrolling'", "duplicate"),
        ("'flip'", "'spawn'", "reserved"),
        ("'flip'", "'flip','flip'", "duplicate"),
        ("'flip'", "[2]='flip'", "dense"),
    ] {
        fs::write(&policy, valid.replace(from, to)).unwrap();
        check_config(&file, select, Some(message));
    }
    fs::write(
        &policy,
        "error('large message '..string.rep('x',1024*1024))",
    )
    .unwrap();
    check_config(&file, select, Some("large message"));
    fs::write(&policy, "while true do end").unwrap();
    check_config(&file, select, Some("budget"));
    check_config(
        &file,
        "local w=require('wadi'); assert(not pcall(w.lua,'policy.lua')); w.lua('policy.lua')",
        Some("only one Lua policy load attempt"),
    );
    fs::remove_dir_all(dir).unwrap();
}
