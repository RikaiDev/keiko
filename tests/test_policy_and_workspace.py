from __future__ import annotations

import subprocess
import sys
from pathlib import Path

import pytest

from keiko.policy import PolicyDenied, SessionPolicy
from keiko.self_check import prepare_fixture
from keiko.workspace import workspace_digest


def test_symlink_escape_is_denied(tmp_path: Path) -> None:
    workspace = prepare_fixture(tmp_path)
    outside = tmp_path / "outside.txt"
    outside.write_text("secret", encoding="utf-8")
    (workspace / "src" / "outside-link").symlink_to(outside)
    policy = SessionPolicy(
        workspace_root=workspace,
        readable_paths=("src",),
        writable_paths=("src",),
        allowed_commands=(),
    )

    with pytest.raises(PolicyDenied, match="escapes"):
        policy.resolve_path("src/outside-link")


def test_ignored_test_artifacts_do_not_change_workspace_digest(tmp_path: Path) -> None:
    workspace = prepare_fixture(tmp_path)
    before = workspace_digest(workspace)

    subprocess.run(
        (sys.executable, "-m", "pytest", "-q"),
        cwd=workspace,
        check=False,
        capture_output=True,
        text=True,
    )

    assert workspace_digest(workspace) == before
