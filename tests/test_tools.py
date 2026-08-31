from __future__ import annotations

import sys
from pathlib import Path

import pytest

from keiko.governance import QoSContract
from keiko.policy import SessionPolicy
from keiko.self_check import prepare_fixture
from keiko.tools import ToolRuntime
from keiko.types import ToolCall


def test_command_receives_only_forwarded_environment(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    workspace = prepare_fixture(tmp_path)
    command = (
        sys.executable,
        "-c",
        (
            "import os; "
            "print(os.environ.get('KEIKO_ALLOWED', 'missing')); "
            "print(os.environ.get('KEIKO_BLOCKED', 'missing'))"
        ),
    )
    monkeypatch.setenv("KEIKO_ALLOWED", "visible")
    monkeypatch.setenv("KEIKO_BLOCKED", "hidden")
    policy = SessionPolicy(
        workspace_root=workspace,
        readable_paths=("src",),
        writable_paths=("src",),
        allowed_commands=(command,),
        forwarded_environment=("KEIKO_ALLOWED",),
    )
    runtime = ToolRuntime(policy, QoSContract())

    result = runtime.execute(
        ToolCall("environment", "run_command", {"argv": list(command), "cwd": "."})
    )

    assert result.ok
    assert result.data["stdout"] == "visible\nmissing\n"


def test_unknown_tool_is_rejected_before_policy(tmp_path: Path) -> None:
    workspace = prepare_fixture(tmp_path)
    policy = SessionPolicy(
        workspace_root=workspace,
        readable_paths=("src",),
        writable_paths=("src",),
        allowed_commands=(),
    )
    runtime = ToolRuntime(policy, QoSContract())

    result = runtime.execute(ToolCall("unknown", "delete_everything", {}))

    assert not result.ok
    assert result.error_code == "unknown_tool"
