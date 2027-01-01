//! Setups, the local folder and switching, with real files.
use super::{tests::scrolling, *};
use crate::managers::tests::unpack;
use std::sync::atomic::{AtomicU32, Ordering};

struct Folder(PathBuf);

impl Folder {
    fn new(files: &[(&str, &str)]) -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let folder = Self(env::temp_dir().join(format!("wadi-setup-{}-{id}", std::process::id())));
        for (name, text) in files {
            folder.write(name, text);
        }
        folder
    }
    fn write(&self, name: &str, text: &str) {
        let path = self.0.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, format!("local w=require('wadi')\n{text}")).unwrap();
    }
    fn root(&self) -> PathBuf {
        self.0.join("init.lua")
    }
    fn load(&self) -> Result<Config, Fault> {
        Config::load(Some(&self.root()))
    }
    fn next(&self, config: &Config, switch: Option<&str>) -> Result<Config, Fault> {
        config.next(Some(&self.root()), switch.map(Into::into))
    }
    fn error(&self) -> String {
        self.load().err().expect("must not load").to_string()
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn gap(config: &mut Config) -> i32 {
    scrolling(config).layout.gap
}

fn running(config: &Config) -> &str {
    &config.setup.as_ref().unwrap().running
}

fn key(config: &Config, name: &str) -> Option<Action> {
    config.keys.get(&Key::parse(name).unwrap()).cloned()
}

#[test]
fn later_parts_win_and_this_computer_comes_last() {
    let folder = Folder::new(&[
        (
            "init.lua",
            "w.layout {gaps=1, border=1, margin=1}
             w.setup('one')
             w.layout {margin=3}",
        ),
        (
            "setups/one/init.lua",
            "w.layout {gaps=2, border=2, margin=2} w.output('eDP-1', {scale=1})",
        ),
        (
            "local/init.lua",
            "w.layout {border=4} w.output('eDP-1', {scale=1.5})",
        ),
    ]);
    let mut config = folder.load().unwrap();
    let layout = scrolling(&mut config).layout;
    assert_eq!((layout.gap, layout.margin, layout.border), (2, 3, 4));
    assert_eq!(config.outputs["eDP-1"], 180);
    assert_eq!(running(&config), "one");
    assert_eq!(config.setup_note(), ", setup one");
}

#[test]
fn every_folder_except_the_root_file_is_optional() {
    let folder = Folder::new(&[("init.lua", "w.layout {gaps=7}")]);
    let mut config = folder.load().unwrap();
    assert_eq!((gap(&mut config), config.setup), (7, None));
    folder.write("local/init.lua", "w.layout {gaps=8}");
    assert_eq!(gap(&mut folder.load().unwrap()), 8);
}

#[test]
fn each_part_loads_its_own_modules_and_can_share_those_of_the_root() {
    let gaps = |n| format!("w.layout {{gaps={n}}} return {{ {n} }}");
    let folder = Folder::new(&[
        (
            "init.lua",
            "local sizes = require('sizes')
             assert(sizes[1] == 1)
             w.setup('one')
             assert(require('sizes') == sizes and not pcall(require, 'extra'))",
        ),
        ("sizes.lua", &gaps(1)),
        ("shared.lua", "return 'shared'"),
        (
            "setups/one/init.lua",
            "assert(require('sizes')[1] == 2 and require('extra') == 5)
             assert(require('sizes')[1] == 2 and require('shared') == 'shared')",
        ),
        ("setups/one/sizes.lua", &gaps(2)),
        ("setups/one/extra/init.lua", "return 5"),
        (
            "local/init.lua",
            "assert(require('sizes')[1] == 3 and not pcall(require, 'extra'))",
        ),
        ("local/sizes.lua", &gaps(3)),
    ]);
    assert_eq!(gap(&mut folder.load().unwrap()), 3);
}

#[test]
fn a_setup_finds_its_own_window_manager_before_that_of_the_root() {
    let policy = fs::read_to_string("share/wadi/plugins/floating/init.lua").unwrap();
    let folder = Folder::new(&[
        ("init.lua", "w.setup('one')"),
        ("setups/one/init.lua", "w.use(w.lua('policy.lua'))"),
    ]);
    let error = folder.error();
    assert!(error.contains("setups/one/policy.lua"), "{error}");
    fs::write(folder.0.join("policy.lua"), &policy).unwrap();
    let place = |mut config: Config| unpack::<policy::LuaPolicy>(config.take_wm()).0.path;
    assert_eq!(place(folder.load().unwrap()), folder.0.join("policy.lua"));
    fs::write(folder.0.join("setups/one/policy.lua"), &policy).unwrap();
    assert_eq!(
        place(folder.load().unwrap()),
        folder.0.join("setups/one/policy.lua")
    );
}

#[test]
fn a_switch_lasts_until_the_root_names_another_setup() {
    let folder = Folder::new(&[
        (
            "init.lua",
            "w.setup('one')
             w.bind('F1', w.switch_setup('one'))
             w.bind('F2', w.switch_setup('two'))
             w.bind('F3', function() w.focus_left() end)",
        ),
        ("setups/one/init.lua", "w.layout {gaps=1}"),
        ("setups/two/init.lua", "w.layout {gaps=2}"),
        ("setups/three/init.lua", "w.layout {gaps=3}"),
    ]);
    let one = folder.load().unwrap();
    assert_eq!(key(&one, "F2"), Some(Action::Setup("two".into())));
    assert_eq!(one.reachable.iter().collect::<Vec<_>>(), ["one", "two"]);

    let mut two = folder.next(&one, Some("two")).unwrap();
    assert_eq!((gap(&mut two), running(&two)), (2, "two"));
    // The shortcuts back come from the root, so they are still there.
    assert_eq!(key(&two, "F1"), Some(Action::Setup("one".into())));
    let again = folder.next(&two, None).unwrap();
    assert_eq!(running(&again), "two");
    // A replacement worker gets the same names.
    let choice = Choice::from(again.setup.as_ref().unwrap());
    let restarted = Config::load_setup(Some(&folder.root()), Some(&choice)).unwrap();
    assert_eq!(running(&restarted), "two");
    assert_eq!(running(&folder.next(&again, Some("one")).unwrap()), "one");

    // A renamed setup must not block every reload.
    fs::rename(folder.0.join("setups/two"), folder.0.join("setups/new")).unwrap();
    folder.write("init.lua", "w.setup('one') w.switch_setup('new')");
    assert_eq!(running(&folder.next(&two, None).unwrap()), "one");
    assert!(folder.next(&one, Some("two")).is_err());
    fs::rename(folder.0.join("setups/new"), folder.0.join("setups/two")).unwrap();

    // Naming another one is a newer decision than the switch.
    folder.write("init.lua", "w.setup('three')");
    assert_eq!(running(&folder.next(&two, None).unwrap()), "three");
    // An explicit switch is newer still.
    let two = folder.next(&two, Some("two")).unwrap();
    assert_eq!(running(&two), "two");
    assert_eq!(running(&folder.load().unwrap()), "three");
}

#[test]
fn a_function_can_switch_after_the_load() {
    let folder = Folder::new(&[
        (
            "init.lua",
            "w.setup('one')
             local two = w.switch_setup('two')
             w.bind('F2', function() two() end)
             w.bind('F3', function() w.switch_setup('two') end)",
        ),
        ("setups/one/init.lua", ""),
        ("setups/two/init.lua", ""),
    ]);
    let config = folder.load().unwrap();
    let call = |name| {
        let Some(Action::Callback(index)) = key(&config, name) else {
            panic!()
        };
        config.callback(index)
    };
    assert_eq!(call("F2").unwrap(), [Action::Setup("two".into())]);
    assert!(call("F3").is_err());
}

#[test]
fn a_broken_part_rejects_everything_and_names_its_file_and_line() {
    let folder = Folder::new(&[
        ("init.lua", "w.setup('one')"),
        ("setups/one/init.lua", "\nw.layout {gap=1}"),
    ]);
    let error = folder.error();
    assert!(
        error.contains("setups/one/init.lua:3: layout has no option \"gap\""),
        "{error}"
    );
    // Some mistakes only show once everything has run.
    folder.write(
        "setups/one/init.lua",
        "local wm = require('wadi.wm.floating_rust').new() wm.snap = 1 w.use(wm)",
    );
    let error = folder.error();
    assert!(
        error.contains("setups/one/init.lua:2: floating_rust has no option \"snap\""),
        "{error}"
    );
    folder.write("setups/one/init.lua", "w.keyboard {layout='nonsense'}");
    let error = folder.error();
    assert!(error.contains("setup one"), "{error}");
    folder.write("setups/one/init.lua", "\nw.layout {gap=1}");
    // Half a setup must not run, even if the root catches the error.
    folder.write("init.lua", "pcall(w.setup, 'one')");
    assert!(folder.error().contains("layout has no option \"gap\""));
    folder.write("setups/one/init.lua", "");
    folder.write("local/init.lua", "nonsense(");
    assert!(folder.error().contains("local/init.lua:2"));
    fs::remove_file(folder.0.join("local/init.lua")).unwrap();
    fs::create_dir(folder.0.join("local/init.lua")).unwrap();
    assert!(folder.error().contains("local/init.lua"));
}

#[test]
fn unusable_setup_names_and_places_are_errors() {
    let folder = Folder::new(&[
        ("init.lua", ""),
        ("setups/one/init.lua", ""),
        ("outside/init.lua", ""),
    ]);
    for (script, expected) in [
        ("w.setup('none')", "setup \"none\" not found"),
        ("w.setup('nothing')", "setups/nothing/init.lua"),
        ("w.setup('../outside')", "invalid setup name"),
        ("w.setup('')", "invalid setup name"),
        ("w.setup('-x')", "invalid setup name"),
        ("w.setup('one') w.setup('one')", "choose one setup"),
        (
            "w.setup('one') w.switch_setup('nothing')",
            "setups/nothing/init.lua",
        ),
        ("w.setup('one') w.switch_setup('a/b')", "invalid setup name"),
        ("w.bind('F1', w.switch_setup('one'))", "needs wadi.setup"),
    ] {
        folder.write("init.lua", script);
        let error = folder.error();
        assert!(error.contains(expected), "{script}: {error}");
    }
    folder.write("init.lua", "w.setup('one')");
    folder.write("setups/one/init.lua", "w.setup('one')");
    assert!(folder.error().contains("only the main file"));
    folder.write("setups/one/init.lua", "");
    folder.write("local/init.lua", "w.setup('one')");
    assert!(folder.error().contains("only the main file"));
}
