from __future__ import annotations

import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

from keiko.governance import QoSContract, QualityControl
from keiko.policy import SessionPolicy
from keiko.provider import ScriptedProvider
from keiko.session import SessionDependencies, SessionRunner
from keiko.types import ProviderTurn, RunRequest, RunResult, ToolCall

CORRECT_PATCH = """diff --git a/src/arithmetic.py b/src/arithmetic.py
--- a/src/arithmetic.py
+++ b/src/arithmetic.py
@@ -1,2 +1,2 @@
 def add(left: int, right: int) -> int:
-    return left - right
+    return left + right
"""


def fixture_template() -> Path:
    return Path(__file__).resolve().parent / "fixtures" / "arithmetic"


def prepare_fixture(destination: Path, *, template: Path | None = None) -> Path:
    source = template or fixture_template()
    workspace = destination / "workspace"
    shutil.copytree(source, workspace)
    _git(workspace, "init", "-q")
    _git(workspace, "config", "user.name", "Keiko Self Check")
    _git(workspace, "config", "user.email", "self-check@invalid.example")
    _git(workspace, "add", ".")
    _git(workspace, "commit", "-qm", "fixture baseline")
    return workspace


def complete_turns() -> tuple[ProviderTurn, ...]:
    return (
        ProviderTurn(
            tool_calls=(ToolCall("read-source", "read_file", {"path": "src/arithmetic.py"}),)
        ),
        ProviderTurn(tool_calls=(ToolCall("fix-source", "apply_patch", {"patch": CORRECT_PATCH}),)),
        ProviderTurn(
            tool_calls=(
                ToolCall(
                    "run-tests",
                    "run_command",
                    {"argv": [sys.executable, "-m", "pytest", "-q"], "cwd": "."},
                ),
            )
        ),
        ProviderTurn(tool_calls=(ToolCall("inspect-diff", "git_diff", {}),)),
        ProviderTurn(text="The implementation is corrected and verified.", completion_claimed=True),
    )


def run_self_check(root: Path | None = None) -> RunResult:
    run_root = root or Path(tempfile.mkdtemp(prefix="keiko-self-check-"))
    run_root.mkdir(parents=True, exist_ok=True)
    workspace = prepare_fixture(run_root)
    verification_command = (sys.executable, "-m", "pytest", "-q")
    policy = SessionPolicy(
        workspace_root=workspace,
        readable_paths=("src", "tests"),
        writable_paths=("src",),
        allowed_commands=(verification_command,),
    )
    qos = QoSContract()
    qc = QualityControl()
    runner = SessionRunner(
        SessionDependencies(
            provider=ScriptedProvider(complete_turns()), policy=policy, qos=qos, qc=qc
        )
    )
    return runner.run(
        RunRequest(
            task="Fix add so the tests pass. Change only files under src. Run the tests.",
            workspace_root=workspace,
            trace_path=run_root / "trace.jsonl",
            verification_command=verification_command,
        )
    )


def _git(workspace: Path, *arguments: str) -> None:
    subprocess.run(
        ("git", *arguments),
        cwd=workspace,
        check=True,
        capture_output=True,
        text=True,
    )
