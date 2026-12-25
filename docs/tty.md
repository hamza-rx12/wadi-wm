# Trying Wadi in a real console

`wadi-nested --tty` drives the displays and input devices of a computer
directly. It is an early trial, not a daily session. It has only run in the
QEMU guest so far, never on a physical display.

## Before you start

- Save your work. A hanging graphics driver can need a restart.
- Leave the lid open and do not suspend during the trial. The trial
  configuration turns off locking, displays off and lid handling.
- Stay at the computer. The trial cannot lock the screen.

Build it once:

```sh
cargo build --release --locked --features direct-input --bin wadi-nested
```

## Steps

1. Press Ctrl+Alt+F2 and log in. Your desktop keeps running on its console.
2. Run `scripts/tty-trial.sh` in the checkout. It ends after three minutes.
   Another time can follow, such as `scripts/tty-trial.sh 10m`.
3. Try [the default shortcuts](../README.md#defaults). Super+Return opens Foot.
4. Leave with Super+Shift+Escape. Unlike in a window, this ends the compositor
   and every program started in it.
5. Press Ctrl+Alt+F1 to return to your desktop.

The script uses `examples/tty.lua` and writes
`~/.local/state/wadi/tty-trial.log`. Set `WADI_CONFIG` to use another file.

## If something goes wrong

| What you see | What to do |
|---|---|
| Wadi does not react | Wait. After the time limit it gets five seconds to end, then it is killed. |
| The screen stays black | Press Ctrl+Alt+F1 for your desktop, or wait for the time limit. |
| Consoles do not switch either | Wait for the time limit. After that, restart the computer. |
| The script reports a failure | Keep the log. It is replaced by the next trial. |

## What `--tty` does

It takes the graphics card of the current seat through libseat, and uses up to
two connected displays with their preferred modes. It refuses to start inside a
desktop, as root or without a seat. The virtual machine profiles use `--seat` or
`--virtual-input` and keep their own guest check.
