"""Count what a panel repaints on two heads, one rotated, and compare every pixel."""
import time

import heads

HEADER = len(b"P6\n800 600\n255\n")
# The second head shows 300 by 400 units at scale 2.
WIDTH, SCALE = (800, 600), (1, 2)


def exercise(address, control, qmp, logs):
    def until(label, ready, seconds=6):
        deadline = time.monotonic() + seconds
        while time.monotonic() < deadline:
            if result := ready():
                return result
            time.sleep(.05)
        raise RuntimeError(f"missing guest evidence for {label}")

    def capture(port):
        path = logs / f"bars-{port}.ppm"
        qmp("screendump", device="lab", head=port, filename=str(path))
        return path.read_bytes()[HEADER:]

    def look():
        """Pixels painted on each head, pictures blurred and whether a frame is on its way."""
        rows = [line.split() for line in control("look").splitlines()]
        painted = {int(r[1]): int(r[2]) for r in rows if r[:1] == ["painted"]}
        made = next(int(r[1]) for r in rows if r[:1] == ["blurred"])
        state = next(r for r in rows if r[:1] == ["state"])
        return painted, made, state

    def settled():
        last = None
        while True:
            now = until("a finished frame", lambda: (seen := look())[2][-1] == "false" and seen)
            if now == last:
                return now
            last = now
            time.sleep(.05)

    def tell(*commands):
        for command in commands:
            control("bar-" + command.replace(" ", "_"))

    def exact():
        """A screenshot paints everything, a display only what changed."""
        settled()
        for port in (0, 1):
            heads.screenshot(control, port, lambda: capture(port))

    def cost(name, *commands):
        """What the commands painted on each head. Frames of the bar on the same
        head come first, so the other head has painted everything it missed."""
        tell(*[f"nothing {name}"] * 3)
        old, made, _ = settled()
        tell(*commands)
        new, after, _ = settled()
        exact()
        return [new[port] - old[port] for port in (0, 1)], after - made

    until("the first head", lambda: look()[2][1] == "1")
    heads.connector(address, 1, True)
    until("two heads", lambda: look()[2][1] == "3")
    control("bar-on")
    tell("add left top tlr 0 20 20 ffca5e18 0", "add right top tlr 0 20 20 ff1890ca 1")
    exact()
    bar = [WIDTH[port] * 20 * SCALE[port] ** 2 // SCALE[port] for port in (0, 1)]
    for port, name in enumerate(("left", "right")):
        for command in (f"patch {name} 10 4 50 8 ffffffff", f"fill {name} ff405060",
                        f"child {name} 100 4 30 40 ff00ff00", f"tint {name} ff0000ff"):
            painted, _ = cost(name, command)
            if painted[port] != bar[port] or painted[1 - port]:
                raise RuntimeError(f"{command} painted {painted}, not {bar[port]}")
    # A panel over the windows moves, changes its layer and closes on one head only.
    tell("add note top tl 100 60 0 80402000 1")
    exact()
    for command in ("margin note 100 0 0 50", "size note 60 30 0", "layer note overlay",
                    "layer note bottom", "close note"):
        painted, _ = cost("right", command)
        # One of its buffers may still miss the bar.
        if painted[0] or not 0 < painted[1] - bar[1] <= 2 * 200 * 120:
            raise RuntimeError(f"{command} painted {painted}")
    # A popup of its bar shows on that head only, and leaves nothing behind.
    tell("popup tip right 50 0 40 20 bl br 60 40 ff402000")
    exact()
    # Pixman blends the outermost pixels at scale 2.
    if bytes.fromhex("402000") * 76 not in capture(1):
        raise RuntimeError("no popup on the second head")
    for command in ("fill tip 80004020", "child tip 10 10 20 10 ff00ff00", "tint tip ffffff00",
                    "popup tip right 120 0 40 20 bl br 60 40 80402000", "close tip"):
        painted, _ = cost("right", command)
        if painted[0] or not 0 < painted[1] - bar[1] <= 2 * 120 * 80:
            raise RuntimeError(f"{command} painted {painted}")
    # A head that waits for its flip remembers what changes meanwhile.
    missed = lambda: [int(line.split()[2]) for line in control("look").splitlines() if line.startswith("missed ")]
    old = missed()
    for _ in range(16):
        tell("busy")
        exact()
    if not all(b > a for a, b in zip(old, missed())):
        raise RuntimeError(f"no head was busy during a change: {old} {missed()}")
    # Changes while both wait appear together.
    control("hold-flips")
    until("a held flip", lambda: look()[2][-1] == "true")
    tell("fill left ff102030", "fill right ff302010", "patch left 200 4 50 8 ffffffff",
         "add note top tl 100 60 0 ff402000 1", "close note", "patch right 200 4 50 8 ffffffff",
         "popup gone left 100 0 40 20 bl br 60 40 ff402000", "close gone",
         "popup tip right 50 0 40 20 bl br 60 40 ff402000", "fill tip ff004020")
    control("release-flips")
    exact()
    tell("close tip")
    exact()

    # A list of the windows says on which head each one is.
    control("list-on")
    control("list-outputs")
    said = control("list-list")
    places = lambda: {w.split("|")[0]: w.split("|")[3] for w in said.splitlines() if w.startswith("window ")}
    if sorted(places().values()) != ["Virtual-1"] * 3:
        raise RuntimeError(f"windows on wrong heads: {said}")

    # One window on the second head, which shows it transparent.
    for down, order in ((True, ("meta_l", "shift", "o")), (False, ("o", "shift", "meta_l"))):
        for code in order:
            qmp("input-send-event", events=[dict(type="key", data=dict(
                key=dict(type="qcode", data=code), down=down))])
            time.sleep(.02)
    exact()

    # Blurred windows on one head show a panel below them. A CPU draws no blur.
    control("bar-blur")
    host = lambda: control("snapshot").split("APP ")[0]
    until("reload", lambda: "configuration reloaded" in host())
    tell("add low bottom t 200 200 0 ffca5e18 1")
    exact()
    plain = "visual effects need a GPU" in host()
    painted, made = cost("right", "fill low ff1890ca")
    low = 400 * 400 + bar[1]
    if painted[0] or (painted[1] != low or made if plain else painted[1] < low or made != 1):
        raise RuntimeError(f"a panel below windows painted {painted} and made {made} pictures")
    painted, made = cost("right", "patch right 10 4 50 8 ff00ff00")
    if painted != [0, bar[1]] or made:
        raise RuntimeError(f"a panel above windows painted {painted} and made {made} pictures")
    said += control("list-sync")
    if sorted(places().values()) != ["Virtual-1"] * 2 + ["Virtual-2"]:
        raise RuntimeError(f"windows on wrong heads: {said}")
    moved = next(w.split()[1] for w, head in places().items() if head == "Virtual-2")
    # A quick app is gone before the first answer.
    answers = [control(f"list-close_{moved}")]
    until("a closed window", lambda: answers.append(control("list-sync")) or f"closed {moved}" in "".join(answers))
    control("bar-kill")
    exact()
    if any(bytes.fromhex(color) * 8 in capture(port) for port in (0, 1) for color in ("1890ca", "102030")):
        raise RuntimeError("a killed panel left pixels behind")
