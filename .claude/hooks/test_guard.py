"""Run with: python3 -B .claude/hooks/test_guard.py"""
import json
from pathlib import Path
import subprocess
import sys
import unittest

GUARD = Path(__file__).with_name("guard.py")


def code(args, **tool_input):
    return subprocess.run([sys.executable, "-B", GUARD, *args], text=True, capture_output=True,
                          input=json.dumps({"tool_input": tool_input})).returncode


class Guard(unittest.TestCase):
    def check(self, mode, allowed, blocked):
        for expected, commands in ((0, allowed), (2, blocked)):
            for command in commands:
                with self.subTest(mode=mode, command=command):
                    self.assertEqual(code([mode], command=command), expected)

    def test_read(self):
        self.check("read", [
            "grep -rn 'a|b; c' src | head -5", "sed -n '10,40p' src/lib.rs",
            "git log --oneline -5 2>/dev/null && git diff HEAD~1 -- src", "cargo tree --locked",
            "cd src\nls -la", "find src -name '*.rs' 2>&1 | wc -l", "git --no-pager show HEAD",
        ], [
            "echo x > src/a", "cat a >> b", "sed -i s/a/b/ f", "sed -n 'w out' f",
            "find . -delete", "find . -exec rm {} +", "git commit -m x", "git -c a.b=c log",
            "git diff --output=x", "cargo build", "python3 x.py", "ls $(touch x)", "ls `touch x`",
            "ls; rm x", "ls\nrm x", "A=1 ls", "sort -o x y", "git branch -D x", "awk 1 f",
            "rg --pre=sh x", "echo 'unclosed",
        ])

    def test_work(self):
        self.check("work", [
            "cargo test --workspace --locked 2>&1 | tail -20", "git diff --stat",
            "timeout -k 5s 100s python3 -B scripts/headless.py > /tmp/x.log",
            "target/release/wadi --check-config examples/init.lua", "rm -rf /tmp/wadi-check",
            "grep -rn git push docs", "for i in 1 2; do cargo test --lib; done",
        ], [
            "git add -A", "git push", "timeout 5 git reset --hard", "cd x && git stash",
            "sudo ls", "FOO=1 river -c foot", "target/release/wadi-direct --virtual-lab",
            "target/release/wadi-nested", "qemu-system-x86_64 -m 1", "loginctl lock-session",
            "cargo add serde", "cargo update", "rm -rf src", "rm -rf /tmp/../home", "pkill river",
            "for i in 1; do rm -rf src; done", "if true; then sudo ls; fi", "{ git push; }",
        ])

    def test_paths(self):
        root = GUARD.resolve().parents[2]
        for path, expected in (("docs/a.md", 0), ("README.md", 0), ("src/lib.rs", 2),
                               ("docs/../src/lib.rs", 2), ("/etc/passwd", 2), ("README.md.x", 2)):
            for target in {path, str(root / path)}:
                with self.subTest(path=target):
                    self.assertEqual(code(["paths", "docs/", "README.md"], file_path=target),
                                     expected)

    def test_unreadable_input_is_blocked(self):
        self.assertEqual(code(["read"]), 2)
        self.assertEqual(code(["unknown"], command="ls"), 2)


if __name__ == "__main__":
    unittest.main()
