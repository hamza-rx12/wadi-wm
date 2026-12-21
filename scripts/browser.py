"""Test a separate Chromium window and a native picker in an offline session."""

import re

from headless import WADI, Keyboard, Session, private_session, wait_for


def write_pages(root):
    parent = root / "index.html"
    parent.write_text("""<!doctype html>
        <title>Wadi browser test</title>
        <style>body { background: #6b2244 }</style>
        <button autofocus onclick="window.open('child.html', 'secondary', 'popup,width=440,height=330')">Open</button>
        <select><option>First</option><option>Second</option></select>
        <script>
          const picker = document.querySelector('select');
          document.onkeydown = event => {
            if (event.key === 'a') {
              event.preventDefault();
              document.body.style.background = '#408464';
              picker.showPicker();
            }
          };
          picker.onchange = () => {
            if (picker.selectedIndex === 1) document.body.style.background = '#d06c32';
          };
        </script>
    """)
    (root / "child.html").write_text("""<!doctype html>
        <title>Wadi secondary window</title>
        <style>body { background: #164bb2 }</style>
        <script>
          document.onkeydown = event => {
            if (event.key === 'a') document.body.style.background = '#833ccd';
          };
        </script>
    """)
    return parent.as_uri()


def exercise(env, root):
    s = Session(env, root)
    trace = root / "chromium.log"
    try:
        s.wm = s.start(WADI)
        s.expect("windows=0 outputs=2 seats=1")
        keyboard = Keyboard(s)
        app = s.start(
            "unshare",
            "--user",
            "--map-current-user",
            "--net",
            "chromium",
            f"--user-data-dir={root / 'profile'}",
            "--ozone-platform=wayland",
            "--no-first-run",
            "--no-default-browser-check",
            "--disable-background-networking",
            "--disable-gpu",
            f"--app={write_pages(root)}",
            stderr_path=trace,
            WAYLAND_DEBUG="client",
            LIBGL_ALWAYS_SOFTWARE="1",
        )

        def painted(color):
            def matches():
                if app.poll() is not None:
                    raise RuntimeError(f"Chromium exited early with {app.returncode}")
                return bytes.fromhex(color) * 150 in s.capture()

            wait_for(matches, f"Chromium page color #{color}", timeout=10)

        painted("6b2244")
        s.expect(
            "windows=2 outputs=2 seats=1 focus=Some(WindowId(2))",
            keyboard.press("return"),
        )
        painted("164bb2")
        keyboard.press("a")
        painted("833ccd")
        s.expect(
            "windows=1 outputs=2 seats=1 focus=Some(WindowId(1))",
            keyboard.press("close"),
        )

        # The picker is an xdg_popup. It must never become a managed column.
        trace_start = trace.stat().st_size
        offset = keyboard.press("a")
        painted("408464")

        def picker_configured():
            with trace.open("rb") as log:
                log.seek(trace_start)
                return re.search(rb"xdg_popup[#@]\d+\.configure\(", log.read())

        wait_for(picker_configured, "native picker configure")
        keyboard.press("down")
        keyboard.press("return")
        painted("d06c32")
        s.expect("content_width: 557, content_height: 696", keyboard.press("shrink"))
        painted("d06c32")
        counts = re.findall(r"manage windows=(\d+)", s.path.read_text()[offset:])
        if set(counts) != {"1"}:
            raise RuntimeError(
                f"unexpected managed window counts with picker: {counts}"
            )
        s.expect("windows=0 outputs=2 seats=1 focus=None", keyboard.press("close"))
        if app.wait(timeout=5) != 0:
            raise RuntimeError("Chromium failed to exit cleanly")
        keyboard.close()
        s.wm.terminate()
        if s.wm.wait(timeout=3) != 0:
            raise RuntimeError("manager failed to release control")
        print(
            "Chromium secondary window, focus, native picker, resize and close passed"
        )
    except Exception:
        if trace.exists():
            print(trace.read_text(errors="replace")[-2500:])
        print(s.path.read_text()[-2000:])
        raise
    finally:
        s.cleanup()


if __name__ == "__main__":
    private_session(exercise)
