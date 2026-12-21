# -*- coding: utf-8 -*-
"""Check every invoke() against the command it calls.

Three bugs this session had the same shape: a frontend call whose argument
names did not match the Rust command. Tauri rejects those before the command
body runs, so they surface as "invalid args" and say nothing about wallets or
keys — and they only ever appeared when somebody ran the app and pressed the
one button that reaches them.

Rust declares snake_case, the bridge accepts either case, and state/app/window
are injected rather than passed. Everything else has to line up.

Parsing notes, both learned by getting it wrong: a Rust parameter list cannot
be split on commas until its comments are gone, because the comments contain
commas; and a JS object literal's keys are the identifiers that follow `{` or
`,` — anything else picks up the middle of a ternary, `a ? b : c`, as a key
called `b`.
"""
import glob
import os
import io
import re
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
INJECTED = {"state", "app", "window", "webview", "app_handle"}


def camel(s):
    head, *rest = s.split("_")
    return head + "".join(w[:1].upper() + w[1:] for w in rest)


def strip_comments(s):
    s = re.sub(r"/\*.*?\*/", "", s, flags=re.S)
    return re.sub(r"//[^\n]*", "", s)


# --- what the backend declares -------------------------------------------------
commands = {}
for path in glob.glob(ROOT + r"\src-tauri\src\*.rs"):
    src = io.open(path, encoding="utf-8").read()
    for m in re.finditer(
        r"#\[tauri::command\][^\n]*\n\s*(?:pub\s+)?(?:async\s+)?fn\s+(\w+)\s*\(([^)]*)\)",
        src,
        re.S,
    ):
        name, params = m.group(1), strip_comments(m.group(2))
        args = []
        depth = 0
        current = ""
        for ch in params + ",":
            if ch in "<([":
                depth += 1
            elif ch in ">)]":
                depth -= 1
            if ch == "," and depth == 0:
                mm = re.match(r"\s*(?:mut\s+)?(\w+)\s*:(.*)$", current, re.S)
                if mm and mm.group(1) not in INJECTED:
                    # `Option<T>` may be left out entirely — Tauri passes None.
                    # Leaving it out of a call is a choice, not a mismatch.
                    optional = mm.group(2).strip().startswith("Option<")
                    args.append((mm.group(1), optional))
                current = ""
            else:
                current += ch
        commands[name] = args


def literal_keys(body):
    """Top-level keys of an object literal, shorthand included."""
    keys, depth, i = set(), 0, 0
    expect_key = True
    while i < len(body):
        ch = body[i]
        if ch in "{[(":
            depth += 1
        elif ch in "}])":
            depth -= 1
        elif depth == 0 and ch == ",":
            expect_key = True
            i += 1
            continue
        if depth == 0 and expect_key:
            m = re.match(r"\s*(\w+)\s*(:|,|$)", body[i:])
            if m:
                keys.add(m.group(1))
                expect_key = False
                # Skip the value, so a ternary inside it is never read as a key.
                i += m.end() - 1
                continue
            if not ch.isspace():
                expect_key = False
        i += 1
    return keys


# --- what the frontend calls ---------------------------------------------------
problems = []
calls = 0
for path in glob.glob(ROOT + r"\src\*.tsx"):
    src = strip_comments(io.open(path, encoding="utf-8").read())
    for m in re.finditer(r'invoke(?:<[^>]*>)?\(\s*"(\w+)"', src):
        name = m.group(1)
        line = src[: m.start()].count("\n") + 1
        calls += 1
        if name not in commands:
            problems.append((path, line, name, "no such command in the backend"))
            continue

        rest = src[m.end():]
        opened = re.match(r"\s*,\s*\{", rest)
        if not opened:
            passed = set()
        else:
            i = m.end() + opened.end() - 1
            depth, j = 0, i
            while j < len(src):
                if src[j] == "{":
                    depth += 1
                elif src[j] == "}":
                    depth -= 1
                    if depth == 0:
                        break
                j += 1
            passed = literal_keys(src[i + 1 : j])

        expected = [a for a, _ in commands[name]]
        required = [a for a, opt in commands[name] if not opt]
        allowed = set(expected) | {camel(a) for a in expected}
        missing = [a for a in required if a not in passed and camel(a) not in passed]
        extra = [a for a in passed if a not in allowed]
        if missing:
            problems.append((path, line, name, "missing " + ", ".join(sorted(missing))))
        if extra:
            problems.append((path, line, name, "unknown " + ", ".join(sorted(extra))))

print("commands declared      : %d" % len(commands))
print("invoke() calls checked : %d" % calls)
if not problems:
    print("\nevery call matches its command")
    sys.exit(0)

print("\n%d mismatch(es) — each fails at runtime as 'invalid args':\n" % len(problems))
for path, line, name, why in problems:
    print("  %-16s:%-5d %-28s %s" % (path.split("\\")[-1], line, name, why))
sys.exit(1)
