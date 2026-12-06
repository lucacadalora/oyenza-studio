#!/usr/bin/env python3
"""Names this repository never carries.

Speech-to-text in Meeting notes is Jatevo AI's audio API. The service behind
it isn't named anywhere here: not in the app's text, the website, the docs,
comments or tests (AGENTS.md, "Speech-to-text is Jatevo AI's audio API").
So the name isn't written in this file either: every run of letters in every
tracked text file is hashed, window by window, and compared with the hashes
below.

    python3 tools/check_wording.py     # exit 1 and the places, if any
"""
import hashlib
import re
import subprocess
import sys

# (length, SHA-256) of each lowercase name that must not appear, also inside
# a longer word.
BANNED = {(6, "7ecdf70ae591cf1b000e92e8075e008d0a2ef3a82d5a079c7c5cb6d4c976d00a")}
LETTERS = re.compile(r"[a-z]+")


def carries(word: str, seen: dict) -> bool:
    hit = seen.get(word)
    if hit is None:
        hit = any(
            hashlib.sha256(word[i : i + n].encode()).hexdigest() == digest
            for n, digest in BANNED
            for i in range(len(word) - n + 1)
        )
        seen[word] = hit
    return hit


def main() -> int:
    names = subprocess.run(["git", "ls-files", "-z"], capture_output=True, check=True).stdout.split(b"\0")
    seen: dict = {}
    places = []
    for name in filter(None, names):
        try:
            data = open(name, "rb").read()
        except OSError:
            continue
        if b"\0" in data[:8192]:
            continue  # a picture, a font: not text
        for n, line in enumerate(data.decode("utf-8", "replace").lower().splitlines(), 1):
            if any(carries(w, seen) for w in set(LETTERS.findall(line))):
                places.append(f"{name.decode()}:{n}")
    if places:
        print("A name this repository never carries is in:")
        for p in places:
            print(f"  {p}")
        print('Say "Jatevo AI\'s audio API" (or "the speech service" in code) instead: see AGENTS.md.')
        return 1
    print("wording: ok")
    return 0


if __name__ == "__main__":
    sys.exit(main())
