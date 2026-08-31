from __future__ import annotations

import hashlib
import os
import subprocess
from pathlib import Path


def workspace_digest(root: Path) -> str:
    resolved_root = root.resolve(strict=True)
    digest = hashlib.sha256()
    listed = subprocess.run(
        ("git", "ls-files", "--cached", "--others", "--exclude-standard", "-z"),
        cwd=resolved_root,
        check=True,
        capture_output=True,
    )
    relative_paths = sorted(item for item in listed.stdout.split(b"\0") if item)

    for encoded_relative in relative_paths:
        relative = os.fsdecode(encoded_relative)
        path = resolved_root / relative
        resolved_path = path.resolve(strict=False)
        if not resolved_path.is_relative_to(resolved_root):
            raise ValueError(f"Tracked path escapes the workspace: {relative!r}")
        digest.update(encoded_relative)
        digest.update(b"\0")
        if path.is_symlink():
            digest.update(b"symlink\0")
            digest.update(os.readlink(path).encode("utf-8"))
        else:
            digest.update(b"file\0")
            digest.update(path.read_bytes())
        digest.update(b"\0")
    return digest.hexdigest()
