#!/usr/bin/env python3
"""PreToolUse guard for Wadi subagents. Exit 2 blocks the call and explains why.

usage: guard.py read|work            for Bash
       guard.py paths PREFIX...      for Edit and Write

`read` is an allowlist. `work` allows builds and private harnesses, but keeps
commits, the live session and system state with the lead. This catches
mistakes. It is not a sandbox: a script run in `work` mode can do anything.
"""
import json
import os
from pathlib import Path
import re
import shlex
import sys

READERS = set("cat cd cmp cut diff du echo file find git cargo grep head ls nl printf pwd rg "
              "sed sort stat tail test tr true uniq wc which".split())
GIT = set("blame cat-file describe diff grep log ls-files ls-tree merge-base rev-parse "
          "shortlog show status".split())
CARGO_READ = {"metadata", "tree"}
CARGO_LEAD = set("add install login owner publish remove uninstall update yank".split())
SYSTEM = set("chvt crontab dd doas halt hyprctl killall loginctl modprobe pkexec pkill poweroff "
             "reboot shutdown su sudo systemctl udevadm wlr-randr".split())
COMPOSITORS = {"Hyprland", "river", "sway", "wadi", "wadi-direct", "wadi-nested"}
WRAPPERS = set("command env exec nice nohup setsid time timeout "
               "! { do then else elif if while until".split())


class Blocked(Exception):
    pass


def segments(command):
    lexer = shlex.shlex(command.replace("\\\n", " ").replace("\n", " ; "),
                        posix=True, punctuation_chars=True)
    lexer.commenters = ""
    lexer.whitespace_split = True
    part = []
    for token in lexer:
        if token and set(token) <= set(";|&()"):
            if part:
                yield part
            part = []
        else:
            part.append(token)
    if part:
        yield part


def subcommand(args):
    return next((a for a in args if not a.startswith(("-", "+"))), "")


def git(args):
    # Global options such as -c can name a program to run.
    while args and args[0] == "--no-pager":
        args = args[1:]
    if not args or args[0] not in GIT:
        raise Blocked("only read-only git is allowed. The lead owns branches, staging and commits")
    if any(a.startswith(("--output", "--ext-diff", "--textconv", "--open-files", "-O"))
           for a in args):
        raise Blocked("git option can write files or run programs")


def read(command):
    if re.search(r"`|\$\(|[<>]\(|<<", command):
        raise Blocked("no substitutions or heredocs in read-only agents")
    for part in segments(command):
        words, i = [], 0
        while i < len(part):
            token = part[i]
            if token and set(token) <= set("<>&"):
                target = part[i + 1] if i + 1 < len(part) else ""
                if ">" in token and target not in ("/dev/null", "1", "2"):
                    raise Blocked("read-only agents cannot write files")
                i += 2
                continue
            words.append(token)
            i += 1
        if not words:
            continue
        name, args = words[0], words[1:]
        if name not in READERS:
            raise Blocked(f"{name!r} is not on the read-only list. Ask the lead to run it")
        if name == "git":
            git(args)
        elif name == "cargo" and subcommand(args) not in CARGO_READ:
            raise Blocked("only cargo tree and metadata are read-only")
        elif name == "find" and any(re.match(r"-(delete|exec|ok|fprint|fls)", a) for a in args):
            raise Blocked("find action can change files")
        elif name == "sed" and not (args and args[0] == "-n" and len(args) > 1
                                    and re.fullmatch(r"[0-9,$;p ]+", args[1])
                                    and not any(a.startswith("-") for a in args[2:])):
            raise Blocked("use sed only as: sed -n 'START,ENDp' FILE")
        elif name == "rg" and any(a.startswith(("--pre", "--hostname-bin")) for a in args):
            raise Blocked("rg option runs a program")
        elif name == "sort" and any(re.match(r"-[a-zA-Z]*o|--(o|co)", a) for a in args):
            raise Blocked("sort option writes a file or runs a program")


def work(command):
    for part in segments(command):
        for i, token in enumerate(part):
            if os.path.basename(token) == "git" and (i == 0 or part[0] != "grep"):
                git(part[i + 1:])
                break
        words = list(part)
        while words and (re.match(r"[A-Za-z_]\w*=", words[0]) or words[0] in WRAPPERS
                         or words[0].startswith("-") or re.fullmatch(r"[\d.]+[smhd]?", words[0])):
            words.pop(0)
        if not words:
            continue
        name, args = os.path.basename(words[0]), words[1:]
        if name in SYSTEM or name.startswith(("mkfs", "qemu-system")):
            raise Blocked(f"{name} touches the system or session. Ask the lead")
        if name in COMPOSITORS and "--check-config" not in args:
            raise Blocked("start compositors only through the private harnesses in scripts/")
        if name == "cargo" and subcommand(args) in CARGO_LEAD:
            raise Blocked("dependency and publishing changes need the lead")
        if name == "rm" and any(not a.startswith("-") and
                                (".." in a or not a.startswith("/tmp/")) for a in args):
            raise Blocked("delete only your own files under /tmp")


def paths(target, prefixes, root):
    try:
        relative = Path(os.path.realpath(root / target)).relative_to(root).as_posix()
    except ValueError:
        raise Blocked("edit only files inside the repository") from None
    if not any(relative == p or (p.endswith("/") and relative.startswith(p)) for p in prefixes):
        raise Blocked(f"{relative} is outside this agent's files. Report the change to the lead")


def main():
    mode, *rest = sys.argv[1:]
    given = json.load(sys.stdin)["tool_input"]
    if mode == "paths":
        paths(given["file_path"], rest, Path(__file__).resolve().parents[2])
    else:
        {"read": read, "work": work}[mode](given["command"])


if __name__ == "__main__":
    try:
        main()
    except Blocked as reason:
        sys.exit(print(f"wadi guard: {reason}", file=sys.stderr) or 2)
    except Exception as error:  # An unreadable request must not pass.
        sys.exit(print(f"wadi guard: could not check this call: {error!r}", file=sys.stderr) or 2)
