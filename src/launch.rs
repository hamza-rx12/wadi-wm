//! Start programs named by the user and collect their exit status. The host
//! is always the parent, so a WM worker can crash without taking them along.
use std::process::{Child, Command, Stdio};

#[derive(Default)]
pub struct Launcher(Vec<Child>);

impl Launcher {
    pub fn start(&mut self, argv: &[String], prepare: impl FnOnce(&mut Command)) -> Option<u32> {
        let (program, args) = argv.split_first()?;
        let mut command = Command::new(program);
        command.args(args).stdin(Stdio::null());
        prepare(&mut command);
        match command.spawn() {
            Ok(child) => {
                let id = child.id();
                self.0.push(child);
                Some(id)
            }
            Err(e) => {
                diagnostic!("wadi: starting {program:?}: {e}");
                None
            }
        }
    }

    /// Only wadi-nested repeats held programs. River never asks.
    #[allow(dead_code)]
    pub fn running(&self, id: u32) -> bool {
        // The kernel cannot reuse the number of a child we have not reaped.
        self.0.iter().any(|child| child.id() == id)
    }

    /// Call after SIGCHLD. One signal can stand for several exits.
    pub fn reap(&mut self, trace: bool) {
        self.0.retain_mut(|child| match child.try_wait() {
            Ok(None) => true,
            Ok(Some(status)) => {
                if trace || !status.success() {
                    diagnostic!("wadi: child {} exited with {status}", child.id());
                }
                false
            }
            Err(e) => {
                diagnostic!("wadi: waiting for child {}: {e}", child.id());
                false
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn keeps_arguments_whole_and_collects_every_exit() {
        // The default build has no tempfile crate.
        let out = std::env::temp_dir().join(format!("wadi-launch-{}", std::process::id()));
        let mut launcher = Launcher::default();
        launcher.start(&[], |_| panic!("nothing to start"));
        launcher.start(&["/nonexistent/wadi".into()], |_| {});
        assert!(launcher.0.is_empty());
        let script = r#"printf '%s|' "$#" "$1" "$EXTRA" > "$2""#;
        let argv = ["sh", "-c", script, "sh", "two  words; $HOME"];
        let mut argv: Vec<String> = argv.map(Into::into).into();
        argv.push(out.to_str().unwrap().into());
        launcher.start(&argv, |command| {
            command.env("EXTRA", "set");
        });
        for _ in 0..50 {
            launcher.start(&["true".into()], |_| {});
        }
        let limit = Instant::now() + Duration::from_secs(10);
        while !launcher.0.is_empty() {
            assert!(Instant::now() < limit);
            launcher.reap(false);
            std::thread::sleep(Duration::from_millis(5));
        }
        let text = std::fs::read_to_string(&out).unwrap();
        std::fs::remove_file(out).unwrap();
        assert_eq!(text, "2|two  words; $HOME|set|");
    }
}
