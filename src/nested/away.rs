//! Lock and switch displays off without help from another program. The
//! password screen is a program of its own, so its crash cannot unlock.
use super::Host;
use crate::config::Idle;
use rustix::fs::{Access, access};
use std::{
    path::Path,
    time::{Duration, Instant},
};

/// How often a lock program that died is started again before a key press.
const ATTEMPTS: u8 = 3;

pub(super) struct Away {
    /// Only a host that owns its displays may lock or switch them off.
    owned: bool,
    settings: Option<Idle>,
    last: Instant,
    /// How much of the current idle time has been handled.
    done: Duration,
    locked: Instant,
    darkened: bool,
    held: bool,
    program: Option<u32>,
    attempts: u8,
}

impl Away {
    pub fn new(owned: bool) -> Self {
        let now = Instant::now();
        Self {
            owned,
            settings: None,
            last: now,
            done: Duration::ZERO,
            locked: now,
            darkened: false,
            held: false,
            program: None,
            attempts: 0,
        }
    }

    /// Input arrived, or something on screen holds idling back.
    pub fn restart(&mut self, held: bool) {
        self.held = held;
        self.last = Instant::now();
        self.done = Duration::ZERO;
        self.darkened = false;
    }

    pub fn before_sleep(&self) -> bool {
        self.settings.as_ref().is_some_and(|s| s.before_sleep)
    }

    #[cfg_attr(not(feature = "direct-input"), allow(dead_code))]
    pub fn lid(&self) -> bool {
        self.settings.as_ref().is_some_and(|s| s.lid)
    }

    pub fn held(&self) -> bool {
        self.held
    }

    pub fn lock_started(&mut self) {
        self.locked = Instant::now();
        self.darkened = false;
    }

    /// Someone is there, so a lock program that keeps failing gets a chance.
    pub fn retry(&mut self) {
        self.attempts = 0;
    }

    fn dark_at(&self, locked: bool) -> Option<Instant> {
        let settings = self.settings.as_ref().filter(|_| !self.darkened)?;
        let after = |start: Instant, time: Option<u32>| time.map(|s| start + seconds(s));
        let usual = after(self.last, settings.displays_off);
        let sooner =
            after(self.last.max(self.locked), settings.displays_off_locked).filter(|_| locked);
        match (usual, sooner) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }

    /// Times still ahead in this stretch without input.
    fn next(&self, locked: bool, active: bool) -> Option<Instant> {
        let settings = self.settings.as_ref().filter(|_| !self.held)?;
        let programs = settings.programs.iter().map(|(time, _)| *time);
        let lock = settings.lock.filter(|_| !locked);
        programs
            .chain(lock)
            .map(seconds)
            .filter(|time| *time > self.done)
            .map(|time| self.last + time)
            .chain(self.dark_at(locked).filter(|_| active))
            .min()
    }
}

fn seconds(n: u32) -> Duration {
    Duration::from_secs(n.into())
}

/// Whether starting this would find a program, as execvp looks for it.
pub(super) fn installed(program: &str) -> bool {
    let runs = |path: &Path| path.is_file() && access(path, Access::EXEC_OK).is_ok();
    if program.contains('/') {
        return runs(Path::new(program));
    }
    std::env::var_os("PATH")
        .is_some_and(|paths| std::env::split_paths(&paths).any(|dir| runs(&dir.join(program))))
}

impl Host {
    pub(super) fn apply_idle(&mut self) {
        let Some(new) = self.engine.idle.take() else {
            return;
        };
        if !self.away.owned {
            return;
        }
        if self.away.settings.as_ref() != Some(&new)
            && !new.lock_program.first().is_some_and(|p| installed(p))
        {
            diagnostic!(
                "wadi-nested: {} is not installed, so Wadi cannot lock the screen",
                new.lock_program.first().map_or("", String::as_str)
            );
        }
        let timed = [new.lock, new.displays_off, new.displays_off_locked];
        self.want_helper(
            // A closing lid can mean sleep, which must wait for the lock.
            new.before_sleep
                || new.lid
                || !new.programs.is_empty()
                || timed.iter().any(Option::is_some),
        );
        self.away.settings = Some(new);
    }

    pub(super) fn away_timeout(&self) -> Option<Duration> {
        let next = self.away.next(self.screen.is_some(), self.active)?;
        Some(next.saturating_duration_since(Instant::now()))
    }

    /// Runs before drawing, so a display that goes dark is not drawn again.
    pub(super) fn run_away(&mut self) {
        self.replace_locker();
        // Input of this turn has not restarted the times yet.
        if self.idle.touched {
            return;
        }
        let now = Instant::now();
        let locked = self.screen.is_some();
        if self
            .away
            .next(locked, self.active)
            .is_none_or(|next| next > now)
        {
            return;
        }
        let idle = now - self.away.last;
        let done = std::mem::replace(&mut self.away.done, idle);
        let due = |time: u32| (done < seconds(time)) && seconds(time) <= idle;
        let dark = self.active && self.away.dark_at(locked).is_some_and(|at| at <= now);
        let Some(settings) = &self.away.settings else {
            return;
        };
        let lock = settings.lock.is_some_and(due);
        // These come from the configuration itself, so a lock allows them.
        let programs: Vec<_> = settings
            .programs
            .iter()
            .filter(|(time, _)| due(*time))
            .map(|(_, argv)| argv.clone())
            .collect();
        for argv in &programs {
            self.start(argv);
        }
        if lock {
            self.lock_screen();
        }
        if dark {
            self.away.darkened = true;
            self.displays_off();
        }
    }

    pub(super) fn locker_running(&self) -> bool {
        self.away
            .program
            .is_some_and(|id| self.children.running(id))
    }

    /// Its work is done, even if a wrapper around it runs on. The next lock
    /// must not wait for that.
    pub(super) fn unlocked(&mut self) {
        self.away.program = None;
    }

    /// Never hides the screen by itself. Without a program that can ask for
    /// the password, nothing could unlock it again.
    pub(super) fn lock_screen(&mut self) {
        let running = self
            .away
            .program
            .is_some_and(|id| self.children.running(id));
        if running || self.screen.as_ref().is_some_and(|s| s.owned()) {
            return;
        }
        if !self.away.owned {
            diagnostic!("wadi-nested: only a Wadi that owns the displays can lock the screen");
            return;
        }
        let Some(argv) = self.away.settings.as_ref().map(|s| s.lock_program.clone()) else {
            return;
        };
        if argv.first().is_some_and(|program| installed(program)) {
            self.away.program = self.start(&argv);
        } else {
            diagnostic!(
                "wadi-nested: not locking, {} is not installed",
                argv.first().map_or("", String::as_str)
            );
            self.away.attempts = ATTEMPTS;
        }
    }

    /// The screen stays black and locked after its program died. Start it
    /// again, but do not loop over one that cannot work.
    fn replace_locker(&mut self) {
        let Some(screen) = &self.screen else {
            self.away.attempts = 0;
            return;
        };
        let running = self
            .away
            .program
            .is_some_and(|id| self.children.running(id));
        if screen.owned() || running || self.away.attempts >= ATTEMPTS {
            return;
        }
        self.away.attempts += 1;
        diagnostic!("wadi-nested: the lock program is gone, starting it again");
        self.lock_screen();
    }

    pub(super) fn displays_off(&mut self) {
        if self.away.owned {
            self.power.sleep(&self.outputs.heads);
        } else {
            diagnostic!("wadi-nested: only a Wadi that owns the displays can switch them off");
        }
    }

    /// What Lua callbacks asked of the host.
    pub(super) fn answer(&mut self) {
        for ask in std::mem::take(&mut self.engine.asks) {
            match ask {
                super::wm::Ask::Lock => self.lock_screen(),
                super::wm::Ask::DisplaysOff => self.displays_off(),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn away(settings: Idle) -> Away {
        let mut away = Away::new(true);
        away.settings = Some(settings);
        away
    }

    #[test]
    fn the_next_time_follows_the_lock_and_what_was_handled() {
        let mut a = away(Idle {
            programs: vec![(400, vec!["x".into()])],
            ..Idle::default()
        });
        let wait =
            |a: &Away, locked, active| a.next(locked, active).map(|at| (at - a.last).as_secs());
        assert_eq!(wait(&a, false, true), Some(300));
        a.done = seconds(300);
        assert_eq!(wait(&a, false, true), Some(330));
        // A lock taken after 310 seconds brings the dark forward or not at all.
        a.locked = a.last + seconds(310);
        assert_eq!(wait(&a, true, true), Some(330));
        a.locked = a.last + seconds(200);
        assert_eq!(wait(&a, true, true), Some(230));
        // Another console owns the displays, so only programs remain.
        assert_eq!(wait(&a, true, false), Some(400));
        a.darkened = true;
        assert_eq!(wait(&a, true, true), Some(400));
        a.done = seconds(400);
        assert_eq!(wait(&a, true, true), None);
        a.restart(true);
        assert_eq!(wait(&a, false, true), None);
        a.restart(false);
        assert_eq!(wait(&a, false, true), Some(300));
    }

    #[test]
    fn nothing_configured_needs_no_timer() {
        let a = away(Idle {
            lock: None,
            displays_off: None,
            displays_off_locked: None,
            ..Idle::default()
        });
        assert!(a.next(false, true).is_none() && a.next(true, true).is_none());
        assert!(Away::new(false).next(false, true).is_none());
    }

    #[test]
    fn finds_programs_like_a_shell_does() {
        assert!(installed("sh") && installed("/bin/sh"));
        assert!(!installed("wadi-no-such-program") && !installed("/bin") && !installed(""));
        assert!(!installed("/etc/passwd"));
    }
}
