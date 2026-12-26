# Wadi in a real console

`wadi-nested --tty` drives the displays and input devices of a computer
directly. The owner's laptop is the only real computer it has run on, in short
sessions.

## Install it

On Arch, build the package from this checkout. It asks for your password.

```sh
cd packaging/arch && makepkg -si
```

| Installed | Purpose |
|---|---|
| `/usr/bin/wadi-session` | Start Wadi on the console you logged in to |
| `/usr/bin/wadi` | Check a configuration, list and copy setups and plugins. Started alone it still looks for River. |
| `/usr/lib/wadi/` | The compositor and its helper |
| `/usr/share/wayland-sessions/wadi.desktop` | An entry for [login screens](#login-screens) |
| `/usr/share/wadi/` | Shipped [plugins and setups](configuration.md#plugins-and-shipped-files) |

Install `swaylock` too, or nothing can lock the screen. X11 apps need
`xwayland-satellite`. `pacman -R wadi-git`
removes everything except your own `~/.config/wadi`.

## Start a session

1. Press Ctrl+Alt+F3 and log in. Your desktop keeps running on its console.
2. Run `wadi-session`. It has no time limit.
3. Leave with Super+Shift+Escape. This closes its windows. Then type `exit`,
   because the console stays logged in.

If Wadi fails, the command shows the reason, waits for Enter and logs you out.
The screen may have been locked, so it never returns to an open shell then.

The log is `~/.local/state/wadi/session.log`, with one older copy. Options such
as `--wm-mode=embedded` go to the compositor.

### Beside another desktop

All desktops of one login share a D-Bus session bus, and only one of them can
hear a video that wants the screen to stay on. If another desktop already does,
`wadi-session` asks:

| Answer | Videos keep Wadi awake | Apps reach your keyring |
|---|---|---|
| Enter, start anyway | Only after the other desktop closes | Yes |
| `p`, a private session | Yes | No, so some apps ask you to sign in again |
| `q`, do not start | | |

`wadi-session --private` chooses the private session directly. Logging out of
the other desktop first avoids the choice. In both cases close a browser there
before you open it in Wadi, because it allows one copy per profile.

### Login screens

The package adds `/usr/share/wayland-sessions/wadi.desktop`. Login screens with a
list of desktops, such as SDDM and GDM, read that folder. None was tried yet.
Omarchy's own login screen has no list and always starts Hyprland.

## A short trial with a time limit

`scripts/tty-trial.sh` runs a build from the checkout and always ends by itself.
Use it after changing the compositor.

### Before you start

- Save your work. A hanging graphics driver can need a restart.
- Leave the lid open and do not suspend during the trial. `examples/tty.lua`
  turns off locking, displays off and lid handling. Your own configuration only
  does so if you wrote it there, and a lock then needs your password.
- Stay at the computer. The trial does not lock the screen, and the console
  stays logged in after it ends.
- Disconnect external monitors. If one refuses its picture, the whole trial ends.
- If you can, log in from another device over SSH. `sudo chvt 1` there returns
  to your desktop when the keyboard does not.

Build it once:

```sh
cargo build --release --locked --features direct-input --bin wadi-nested
```

### Steps

1. Press Ctrl+Alt+F2 and log in. Your desktop keeps running on its console.
2. Run `scripts/tty-trial.sh` in the checkout. It ends after three minutes.
   Another time can follow, such as `scripts/tty-trial.sh 90s`. Your desktop sees
   no input meanwhile, so its own idle rules can lock or suspend.
3. Try [the default shortcuts](../README.md#defaults). Super+Return opens Foot.
4. Leave with Super+Shift+Escape. Unlike in a window, this ends the compositor
   and closes its windows.
5. Press Ctrl+Alt+F1 to return to your desktop.

The script uses `~/.config/wadi/init.lua`, or `examples/tty.lua` without one, and writes
`~/.local/state/wadi/tty-trial.log`. Set `WADI_CONFIG` to use another file.

## If something goes wrong

| What you see | What to do |
|---|---|
| Wadi does not react | Wait. After the time limit it gets five seconds to end, then it is killed. |
| The screen stays black | Press Ctrl+Alt+F1 for your desktop, or wait for the time limit. |
| Consoles do not switch either | Wait for the time limit. After that, restart the computer. |
| The script reports a failure | Keep a copy of the log. Only one older one stays, as `tty-trial.log.old`. |

## What `--tty` does

It takes the graphics card of the current seat through libseat, and uses up to
two connected displays with their preferred modes. It refuses to start inside a
desktop, as root or without a seat. The virtual machine profiles use `--seat` or
`--virtual-input` and keep their own guest check.

It clears what another desktop left on the displays and uses one of them after
the other, the laptop panel first. A color tint from a night mode can remain. If
the kernel refuses a picture for three seconds, Wadi ends and logs the reason.

## Evidence

The owner ran it on 25 December 2026 on a Radeon laptop with a 2880x1800 panel at
120 Hz. The first log shows Pixman, because the GPU check used a buffer layout that
the display cannot show. After the fix two more runs used GLES on the Radeon.
The owner found the picture and three-finger swipes smooth, and console switches
worked. Power, latency, long sessions, suspend and external displays are untested.

The guest profile `--tty` uses seatd. `--login` starts Wadi through PAM in a
session of the real logind, with D-Bus and polkit from the installed packages.
Both check one and two displays, a display that leaves and returns, the
configured scale, console switches, the shortcut and the time limit. With the IPC
engine they also send a late stop request to a locked screen. `--login` also kills a running Wadi, after
which the consoles and the keyboard work, and runs `wadi-session` with the
shipped floating setup, beside a stand-in for another desktop and like a login
screen. This passed in both engine modes, with
Pixman and with GLES.

The guest cannot show how amdgpu, a real panel, its refresh or its power saving
behave. The first trial does not meet every row of the
[hardware gates](hardware-readiness.md#before-touching-a-display): it shares the
computer with a running desktop. The time limit replaces the rehearsed way to
stop it from outside.
