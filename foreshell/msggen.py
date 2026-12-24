"""Synthesize free-text slots (commit messages) from what is actually staged.

``git add README.md`` -> ``git commit -m "update readme"``
"""
from __future__ import annotations

import os
import subprocess
import time
from typing import Dict, List, Optional, Tuple

from . import shellparse

_VERB = {"A": "add", "M": "update", "D": "remove", "R": "rename", "C": "copy", "T": "update"}
_DOC_EXT = {".md", ".txt", ".rst", ".adoc", ""}
_cache: Dict[str, Tuple[float, List[Tuple[str, str]]]] = {}


def staged_files(cwd: Optional[str], ttl: float = 2.0) -> List[Tuple[str, str]]:
    if not cwd or not os.path.isdir(cwd):
        return []
    hit = _cache.get(cwd)
    now = time.monotonic()
    if hit and now - hit[0] < ttl:
        return hit[1]
    files: List[Tuple[str, str]] = []
    try:
        out = subprocess.run(
            ["git", "-C", cwd, "diff", "--cached", "--name-status", "--no-renames"],
            capture_output=True, text=True, timeout=0.5,
        )
        if out.returncode == 0:
            for line in out.stdout.splitlines():
                parts = line.split("\t")
                if len(parts) >= 2:
                    files.append((parts[0][:1], parts[-1]))
    except (OSError, subprocess.SubprocessError):
        pass
    _cache[cwd] = (now, files)
    return files


def git_summary(cwd: Optional[str]) -> Optional[str]:
    """One-line repo state for the LLM prompt: branch + staged/modified files."""
    if not cwd or not os.path.isdir(cwd):
        return None
    try:
        out = subprocess.run(
            ["git", "-C", cwd, "status", "--porcelain=v1", "--branch"],
            capture_output=True, text=True, timeout=0.5,
        )
    except (OSError, subprocess.SubprocessError):
        return None
    if out.returncode != 0:
        return None
    lines = out.stdout.splitlines()
    branch = lines[0][3:].split("...")[0] if lines and lines[0].startswith("##") else "?"
    staged = [ln[3:] for ln in lines[1:] if ln[:1] not in (" ", "?")]
    modified = [ln[3:] for ln in lines[1:] if ln[1:2] == "M"]
    untracked = [ln[3:] for ln in lines[1:] if ln.startswith("??")]
    parts = [f"branch {branch}"]
    if staged:
        parts.append("staged: " + ", ".join(staged[:5]) + (" …" if len(staged) > 5 else ""))
    if modified:
        parts.append("modified: " + ", ".join(modified[:5]) + (" …" if len(modified) > 5 else ""))
    if untracked:
        parts.append(f"{len(untracked)} untracked")
    return "; ".join(parts)


def _nice(path: str, lower: bool) -> str:
    base = os.path.basename(path.rstrip("/")) or path
    stem, ext = os.path.splitext(base)
    if ext.lower() in _DOC_EXT:
        return stem.lower() if lower else stem
    return base


def _join(names: List[str]) -> str:
    if len(names) == 1:
        return names[0]
    return ", ".join(names[:-1]) + " and " + names[-1]


def commit_message(cwd: Optional[str], prev_cmd: Optional[str], lower: bool = True) -> Optional[str]:
    files = staged_files(cwd)
    if not files and prev_cmd and shellparse.head(prev_cmd) == "git add":
        args = [t.value for t in shellparse.words(prev_cmd)[2:] if not t.value.startswith("-")]
        files = [("M", a) for a in args if a not in (".", "*")]
    if not files:
        return None
    verbs = {_VERB.get(s, "update") for s, _ in files}
    verb = verbs.pop() if len(verbs) == 1 else "update"
    if len(files) <= 3:
        msg = f"{verb} {_join([_nice(p, lower) for _, p in files])}"
    else:
        dirs = {os.path.dirname(p) for _, p in files}
        common = os.path.commonpath([p for _, p in files]) if len(dirs) > 1 else dirs.pop()
        msg = f"{verb} {common}" if common else f"{verb} {len(files)} files"
    return msg if lower else msg[:1].upper() + msg[1:]
