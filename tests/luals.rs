//! Exercise the offline entry point with no display or user configuration.
use std::{
    fs,
    os::unix::fs::DirBuilderExt,
    path::Path,
    process::{Command, Output},
};

fn generate(policy: impl AsRef<Path>) -> Output {
    Command::new(env!("CARGO_BIN_EXE_wadi"))
        .env_clear()
        .arg("--luals")
        .arg(policy.as_ref())
        .output()
        .unwrap()
}

fn types(policy: impl AsRef<Path>) -> String {
    let output = generate(policy);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

#[test]
fn exact_modules_preserve_factory_identity_and_layout_spelling() {
    for (selector, id) in [
        ("scrolling", "scrolling"),
        ("floating_rust", "floating_rust"),
        ("share/wadi/plugins/floating/init.lua", "floating"),
    ] {
        let module = types(selector);
        assert_eq!(module, types(selector));
        let built_in = id != "floating";
        let name = if built_in {
            format!("wadi.wm.{id}")
        } else {
            "_".into()
        };
        assert!(module.starts_with(&format!("---@meta {name}\n")));
        assert!(module.contains(&format!("---@class (exact) Wadi.Settings.{id}\n")));
        assert_eq!(
            module.contains(&format!(
                "---@return Wadi.Settings.{id}\nfunction factory.new()"
            )),
            built_in
        );
        for reserved in ["id", "version", "actions", "border"] {
            assert!(!module.contains(&format!("---@field {reserved}?")));
        }
        if id == "scrolling" {
            assert!(
                module.contains("---@field default_column_width? number|{ pixels: integer } #")
            );
            assert!(module.contains("---@field column_width_px? integer"));
            assert!(module.contains("---@field column_widths? number[]"));
            assert!(!module.contains("snap_distance"));
        } else {
            assert!(module.contains("---@field snap_distance? integer"));
            assert!(!module.contains("column_widths"));
        }
    }
}

#[test]
fn local_edits_replace_nested_fields_and_validate_before_emitting() {
    let dir = std::env::temp_dir().join(format!("wadi-luals-{}", std::process::id()));
    fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
    let file = dir.join("policy.lua");
    let source = r#"
        local function forbidden() error('called a policy handler') end
        return {
            descriptor={id="trial",version=1,fields={
                {name="panel",kind="group",description="Panel settings",fields={
                    {name="edge",kind="choice",choices={"left","right"},default="left",description="Placement"},
                    {name="visible",kind="boolean",default=true,description="Show panel"},
                    {name="width",kind="size",default=.5,description="Panel width"},
                    {name="step",kind="integer",min=0,max=10,default=2,description="Old help"},
                }},
            }},
            initialize=forbidden,update=forbidden,propose=forbidden,
        }
    "#;
    fs::write(&file, source).unwrap();
    let before = types(&file);
    assert!(before.contains("---@class (exact) Wadi.Settings.trial.panel"));
    assert!(before.contains("---@field panel? Wadi.Settings.trial.panel"));
    assert!(before.contains(r#"---@field edge? "left"|"right" # Placement"#));
    assert!(before.contains("---@field visible? boolean"));
    assert!(before.contains("---@field width? number|{ pixels: integer }"));
    assert!(before.contains("---@field step? integer # Old help (0..10)"));

    let changed = source
        .replace("step", "speed")
        .replace("Old help", r"New help\n---@field fake integer")
        .replace("max=10", "max=20");
    fs::write(&file, &changed).unwrap();
    let after = types(&file);
    assert_eq!(after, types(&file));
    assert!(after.contains("---@field speed? integer # New help"));
    assert!(after.contains("(0..20)"));
    assert!(!after.contains("\n---@field fake"));
    assert!(!after.contains("step") && !after.contains("Old help"));

    for (bad, reason) in [
        (source.replace("default=2", "default=11"), "invalid default"),
        (source.replace("step", "edge"), "duplicate field"),
        (source.replace("trial", "scrolling"), "duplicate built-in"),
        (source.replace("Old help", " "), "description"),
    ] {
        fs::write(&file, bad).unwrap();
        let rejected = generate(&file);
        assert!(!rejected.status.success());
        assert!(rejected.stdout.is_empty());
        let diagnostic = String::from_utf8_lossy(&rejected.stderr);
        assert!(
            diagnostic.contains(reason) && diagnostic.contains("policy.lua"),
            "{diagnostic}"
        );
    }
    fs::remove_dir_all(dir).unwrap();
}
