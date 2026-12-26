//! What a person sees when the configuration is wrong, with real files.
use super::*;
use std::sync::atomic::{AtomicU32, Ordering};

struct Tree(PathBuf);

impl Tree {
    fn new(files: &[(&str, &str)]) -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let tree = Self(env::temp_dir().join(format!("wadi-fault-{}-{id}", std::process::id())));
        for (name, text) in files {
            tree.write(name, text);
        }
        tree
    }

    fn write(&self, name: &str, text: &str) {
        let path = self.0.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn main(&self) -> PathBuf {
        self.0.join("init.lua")
    }

    fn load(&self) -> Result<Config, Fault> {
        Config::load(Some(&self.main()))
    }

    /// What a terminal shows, with this folder as the home folder.
    fn shown(&self) -> String {
        let fault = self.load().err().expect("must not load");
        fault.render(self.0.to_str())
    }
}

impl Drop for Tree {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn shown(init: &str) -> String {
    Tree::new(&[("init.lua", init)]).shown()
}

#[test]
fn an_unknown_option_points_to_its_line_in_a_setup_file() {
    let tree = Tree::new(&[
        ("init.lua", "require('wadi').setup('mine')\n"),
        (
            "setups/mine/init.lua",
            "local w = require('wadi')\nrequire('appearance')\n",
        ),
        (
            "setups/mine/appearance.lua",
            "local w = require('wadi')\n\nw.appearance {\n    focused_border = \"#70CAC0\",\n    inactive_border = \"#404650\",\n    corner_radios = 12,\n    title_bars = false,\n}\n",
        ),
    ]);
    assert_eq!(
        tree.shown(),
        "~/setups/mine/appearance.lua:6: appearance has no option \"corner_radios\", did you mean \"corner_radius\"?\n  5 |     inactive_border = \"#404650\",\n> 6 |     corner_radios = 12,\n  7 |     title_bars = false,"
    );
}

#[test]
fn a_wrong_value_points_to_the_option_and_not_to_the_call() {
    assert_eq!(
        shown(
            "local w = require('wadi')\nw.appearance {\n    title_bars = false,\n    focused_border = 'red',\n}\n"
        ),
        "~/init.lua:4: appearance.focused_border must be #RRGGBB\n  3 |     title_bars = false,\n> 4 |     focused_border = 'red',\n  5 | }"
    );
}

#[test]
fn an_unknown_function_of_wadi_is_named_with_the_closest_one() {
    assert_eq!(
        shown("local w = require('wadi')\nw.appearence { title_bars = true }\n"),
        "~/init.lua:2: wadi has no \"appearence\", did you mean \"appearance\"?\n  1 | local w = require('wadi')\n> 2 | w.appearence { title_bars = true }"
    );
    // The same for an action given to bind.
    let text = shown("local w = require('wadi')\nw.bind('Super+H', w.focus_lefft)\n");
    assert!(
        text.starts_with("~/init.lua:2: wadi has no \"focus_lefft\", did you mean \"focus_left\"?"),
        "{text}"
    );
}

#[test]
fn a_missing_module_lists_where_it_looked() {
    assert_eq!(
        shown("local w = require('wadi')\nlocal colors = require('colors')\n"),
        "~/init.lua:2: module \"colors\" not found, looked in ~\n  1 | local w = require('wadi')\n> 2 | local colors = require('colors')"
    );
}

#[test]
fn a_syntax_error_uses_the_line_in_its_message() {
    assert_eq!(
        shown("local w = require('wadi')\nw.layout {\n    gaps = ,\n}\n"),
        "~/init.lua:3: unexpected symbol near ','\n  2 | w.layout {\n> 3 |     gaps = ,\n  4 | }"
    );
}

#[test]
fn an_error_inside_a_module_points_into_the_module() {
    let tree = Tree::new(&[
        ("init.lua", "require('wadi').setup('mine')"),
        ("setups/mine/init.lua", "require('helper')"),
        ("setups/mine/helper.lua", "local x = 1\nerror('no way')\n"),
    ]);
    assert_eq!(
        tree.shown(),
        "~/setups/mine/helper.lua:2: no way\n  1 | local x = 1\n> 2 | error('no way')"
    );
}

#[test]
fn every_settings_function_says_when_an_option_is_unknown() {
    for (call, scope) in [
        ("w.layout {gapz=1}", "layout"),
        ("w.animation {enabeld=true}", "animation"),
        ("w.keyboard {layot='us'}", "keyboard"),
        ("w.touchpad {taps=true}", "touchpad"),
        ("w.idle {lok=10}", "idle"),
        ("w.lock_screen {programm={'x'}}", "lock_screen"),
        ("w.output('DP-1', {scal=2})", "output \"DP-1\""),
        ("w.mouse {mov='Super+Left'}", "mouse"),
        ("w.bind('F1', w.stop, {repeting=true})", "bind"),
        ("w.swipe(3, 'left', w.stop, {locked2=true})", "swipe"),
        ("w.rule {app_id='x', floatin=true}", "rule"),
        ("w.appearance {corner_radios=2}", "appearance"),
        (
            "local p = w.plugin('scrolling') p.gapz = 1 w.use(p)",
            "scrolling",
        ),
    ] {
        let text = shown(&format!("local w = require('wadi')\n{call}"));
        let at = text.find(": ").unwrap();
        assert!(
            text[at..].starts_with(&format!(": {scope} has no option \"")),
            "{call}: {text}"
        );
    }
}

#[test]
fn a_hint_is_only_given_when_one_name_is_clearly_nearest() {
    let text = shown("local w = require('wadi')\nw.touchpad {tab=true}");
    assert!(
        text.contains("touchpad has no option \"tab\", did you mean \"tap\"?"),
        "{text}"
    );
    let text = shown("local w = require('wadi')\nw.mouse {m=true}");
    assert!(text.contains("mouse has no option \"m\"\n"), "{text}");
    let text = shown("local w = require('wadi')\nw.animation {duratio=1, enabled=1}");
    assert!(
        text.contains("animation has no option \"duratio\", did you mean \"duration\"?"),
        "{text}"
    );
}

#[test]
fn names_of_shortcuts_events_plugins_and_setups_get_hints() {
    let text = shown("local w = require('wadi')\nw.bind('Supr+H', w.stop)");
    assert!(
        text.contains("unknown modifier \"Supr\" in \"Supr+H\", did you mean \"Super\"?"),
        "{text}"
    );
    let text = shown("local w = require('wadi')\nw.bind('Mod4+H', w.stop)");
    assert!(text.contains("use \"Super\""), "{text}");
    let text = shown("local w = require('wadi')\nw.on('focus_change', w.stop)");
    assert!(
        text.contains("wadi.on has no event \"focus_change\", did you mean \"focus_changed\"?"),
        "{text}"
    );
    let text = shown("local w = require('wadi')\nw.plugin('floatin')");
    assert!(
        text.contains("plugin \"floatin\" not found, did you mean \"floating\"?"),
        "{text}"
    );
    let tree = Tree::new(&[
        ("init.lua", "require('wadi').setup('gamin')"),
        ("setups/gaming/init.lua", ""),
    ]);
    assert!(
        tree.shown()
            .contains("setup \"gamin\" not found, did you mean \"gaming\"?"),
        "{}",
        tree.shown()
    );
    let text = shown("local w = require('wadi')\nw.plugin('scrollin')");
    assert!(text.contains("did you mean \"scrolling\"?"), "{text}");
}

#[test]
fn an_unknown_action_of_a_plugin_is_named() {
    let text = shown(
        "local w = require('wadi')\nlocal wm = w.plugin('floating_rust')\nw.use(wm)\nw.bind('F1', w.action('move_lefft'))",
    );
    assert!(
        text.starts_with(
            "~/init.lua:4: floating_rust has no action \"move_lefft\", did you mean \"move_left\"?"
        ),
        "{text}"
    );
}

#[test]
fn use_refuses_settings_in_a_second_argument() {
    assert_eq!(
        shown(
            "local w = require('wadi')\nlocal wm = w.plugin('floating_rust')\nw.use(wm, { snap_distance = 4 })\n"
        ),
        "~/init.lua:3: wadi.use takes only the plugin, set its options on the plugin, like wm.gaps = 10, before wadi.use(wm)\n  2 | local wm = w.plugin('floating_rust')\n> 3 | w.use(wm, { snap_distance = 4 })"
    );
}

#[test]
fn the_first_mistake_of_a_table_does_not_depend_on_chance() {
    for _ in 0..8 {
        let text = shown("local w = require('wadi')\nw.touchpad {zzz=1, aaa=2}");
        assert!(text.contains("touchpad has no option \"aaa\""), "{text}");
    }
}

#[test]
fn a_plugin_setting_that_needs_the_whole_file_still_has_a_line() {
    let text = shown(
        "local w = require('wadi')\nlocal wm = w.plugin('floating_rust')\nwm.snap_distnace = 2\nw.use(wm)\n",
    );
    assert!(
        text.starts_with("~/init.lua:3: floating_rust has no option \"snap_distnace\", did you mean \"snap_distance\"?"),
        "{text}"
    );
    // Without a place, the main file is still named.
    let text = shown("local w = require('wadi')\nw.bind('F1', w.switch_setup('x'))");
    assert!(text.starts_with("~/init.lua"), "{text}");
}

#[test]
fn a_shortened_file_name_is_resolved_and_one_that_fits_two_is_left_out() {
    let long = "x".repeat(70);
    let tree = Tree::new(&[
        (
            "init.lua",
            &format!("local w = require('wadi')\nrequire('deep.{long}.mod')\n"),
        ),
        (
            &format!("deep/{long}/mod.lua"),
            "local w = require('wadi')\n\nw.layout {gaps = 1, gapz = 2}\n",
        ),
    ]);
    let text = tree.shown();
    assert!(
        text.starts_with(&format!(
            "~/deep/{long}/mod.lua:3: layout has no option \"gapz\""
        )),
        "{text}"
    );
    assert!(!text.contains("..."), "{text}");

    // Two files that end the same, after Lua cut the front off both.
    let two = |folder: &str| format!("{folder}/{long}/mod.lua");
    let tree = Tree::new(&[
        (
            "init.lua",
            &format!(
                "local w = require('wadi')\nrequire('one.{long}.mod')\nrequire('two.{long}.mod')\n"
            ),
        ),
        (&two("one"), "return 1\n"),
        (
            &two("two"),
            "local w = require('wadi')\nw.layout {gapz = 2}\n",
        ),
    ]);
    // No file, and so no line and no excerpt.
    let text = tree.shown();
    assert!(text.starts_with("layout has no option \"gapz\""), "{text}");
    assert!(!text.contains('\n') && !text.contains("~/"), "{text}");
}

#[test]
fn the_files_a_load_tried_include_those_that_are_missing() {
    let tree = Tree::new(&[
        ("init.lua", "require('wadi').setup('mine')"),
        ("setups/mine/init.lua", "require('helper')"),
        ("setups/mine/helper.lua", ""),
    ]);
    let config = tree.load().unwrap();
    let tried: Vec<&Path> = config.tried.paths().collect();
    assert!(tried.is_sorted() && tried.windows(2).all(|w| w[0] != w[1]));
    for name in [
        "init.lua",
        "setups/mine/init.lua",
        "setups/mine/helper.lua",
        "local/init.lua",
    ] {
        assert!(
            tried.contains(&tree.0.join(name).as_path()),
            "{name}: {tried:?}"
        );
    }
    // Looked for and not there, so a new one must be noticed.
    assert!(config.tried.unchanged());
    let before = config.tried.fingerprint();
    tree.write("local/init.lua", "");
    assert!(!config.tried.unchanged());
    let after = tree.load().unwrap().tried;
    assert_ne!(after.fingerprint(), before);
    assert!(after.unchanged());

    // The same files give the same number, another text does not.
    assert_eq!(tree.load().unwrap().tried, after);
    tree.write("setups/mine/helper.lua", "-- changed");
    assert_ne!(
        tree.load().unwrap().tried.fingerprint(),
        after.fingerprint()
    );
    assert!(!after.unchanged());
    fs::remove_file(tree.0.join("local/init.lua")).unwrap();
    assert_ne!(
        tree.load().unwrap().tried.fingerprint(),
        after.fingerprint()
    );
}

#[test]
fn a_failed_load_keeps_the_list_of_files_and_a_missing_main_file_is_listed() {
    let tree = Tree::new(&[
        ("init.lua", "require('wadi').setup('mine')"),
        ("setups/mine/init.lua", "require('new_module')"),
    ]);
    let fault = tree.load().err().unwrap();
    let tried: Vec<&Path> = fault.tried.paths().collect();
    assert!(
        tried.contains(&tree.0.join("setups/mine/new_module.lua").as_path()),
        "{tried:?}"
    );
    let before = fault.tried.fingerprint();
    tree.write("setups/mine/new_module.lua", "return 1");
    assert!(!fault.tried.unchanged());
    let config = tree.load().unwrap();
    assert_ne!(config.tried.fingerprint(), before);

    let nothing = tree.0.join("nothing.lua");
    let fault = Config::load(Some(&nothing)).err().unwrap();
    assert_eq!(fault.tried.paths().collect::<Vec<_>>(), [nothing.as_path()]);
    assert!(fault.to_string().ends_with("nothing.lua not found"));
}

#[test]
fn an_error_in_a_key_callback_reads_like_one_at_load() {
    let tree = Tree::new(&[(
        "init.lua",
        "local w = require('wadi')\nw.bind('F1', function()\n    w.focus_lefft()\nend)\n",
    )]);
    let config = tree.load().unwrap();
    let Some(Action::Callback(index)) = config.keys.get(&Key::parse("F1").unwrap()) else {
        panic!()
    };
    let fault = config.callback(*index).unwrap_err();
    assert_eq!(
        fault.render(tree.0.to_str()),
        "~/init.lua:3: wadi has no \"focus_lefft\", did you mean \"focus_left\"?"
    );
}

#[test]
fn texts_do_not_outlive_the_load() {
    let tree = Tree::new(&[("init.lua", "local w = require('wadi')")]);
    let sources = Sources::default();
    sources.read(&tree.main()).unwrap();
    assert!(sources.text(&tree.main()).is_some());
    let tried = sources.finish();
    assert!(sources.text(&tree.main()).is_none());
    // Reads after the load pass through and change nothing.
    tree.write("late.lua", "x");
    assert_eq!(
        sources.read(&tree.0.join("late.lua")).unwrap().as_deref(),
        Some("x")
    );
    assert!(sources.finish().paths().next().is_none());
    assert_eq!(tried.paths().count(), 1);
}

#[cfg(feature = "nested")]
#[test]
fn a_fault_crosses_the_ipc_with_paths_that_are_not_text() {
    use std::os::unix::ffi::OsStrExt;
    let tree = Tree::new(&[("init.lua", "x(")]);
    let odd = tree.0.join(std::ffi::OsStr::from_bytes(b"caf\xe9.lua"));
    fs::write(&odd, "").unwrap();
    let mut fault = tree.load().err().unwrap();
    assert!(fault.line.is_some() && !fault.excerpt.is_empty());
    let sources = Sources::default();
    sources.read(&odd).unwrap();
    fault.tried = sources.finish();
    let mut bytes = vec![0; 4096];
    let used = postcard::to_slice(&fault, &mut bytes).unwrap().len();
    let back: Fault = postcard::from_bytes(&bytes[..used]).unwrap();
    assert_eq!(back, fault);
    assert_eq!(back.tried.paths().next(), Some(odd.as_path()));
}

#[test]
fn the_wrong_kind_of_value_and_the_end_of_the_file_read_plainly() {
    assert_eq!(
        shown("local w = require('wadi')\nw.layout('x')\n"),
        "~/init.lua:2: argument 1 must be a table, not a string\n  1 | local w = require('wadi')\n> 2 | w.layout('x')"
    );
    assert_eq!(
        shown("local w = require('wadi')\nw.layout {\n"),
        "~/init.lua:3: unexpected symbol near <eof>\n  2 | w.layout {\n> 3 | "
    );
}
