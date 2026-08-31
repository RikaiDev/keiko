from __future__ import annotations

import json
import sys
from pathlib import Path

import pytest

from keiko.governance import QoSContract, QualityControl
from keiko.policy import SessionPolicy
from keiko.provider import FailingProvider, Provider, ProviderFailure, ScriptedProvider
from keiko.self_check import CORRECT_PATCH, complete_turns, prepare_fixture, run_self_check
from keiko.session import SessionDependencies, SessionRunner
from keiko.trace import TraceIntegrityError, read_trace
from keiko.types import (
    ProviderContext,
    ProviderTurn,
    RunRequest,
    RunResult,
    SessionState,
    ToolCall,
    VerificationOutcome,
)

WRONG_PATCH = """diff --git a/src/arithmetic.py b/src/arithmetic.py
--- a/src/arithmetic.py
+++ b/src/arithmetic.py
@@ -1,2 +1,2 @@
 def add(left: int, right: int) -> int:
-    return left - right
+    return left * right  # intentionally wrong
"""

CORRECT_MULTIPLICATION = """diff --git a/src/arithmetic.py b/src/arithmetic.py
--- a/src/arithmetic.py
+++ b/src/arithmetic.py
@@ -1,2 +1,2 @@
 def add(left: int, right: int) -> int:
-    return left * right  # intentionally wrong
+    return left + right
"""


class RetryOnceProvider:
    name = "retry-once"

    def __init__(self) -> None:
        self.calls = 0

    def next_turn(self, context: ProviderContext) -> ProviderTurn:
        del context
        self.calls += 1
        if self.calls == 1:
            raise ProviderFailure("temporary provider failure")
        if self.calls == 2:
            return ProviderTurn(
                tool_calls=(ToolCall("fix", "apply_patch", {"patch": CORRECT_PATCH}),)
            )
        return ProviderTurn(text="Done.", completion_claimed=True)


def run_session(
    root: Path,
    provider: Provider,
    *,
    qos: QoSContract | None = None,
    allowed_commands: tuple[tuple[str, ...], ...] | None = None,
) -> tuple[RunResult, Path, Path]:
    workspace = prepare_fixture(root)
    command = (sys.executable, "-m", "pytest", "-q")
    policy = SessionPolicy(
        workspace_root=workspace,
        readable_paths=("src", "tests"),
        writable_paths=("src",),
        allowed_commands=allowed_commands or (command,),
    )
    trace_path = root / "trace.jsonl"
    runner = SessionRunner(
        SessionDependencies(
            provider=provider,
            policy=policy,
            qos=qos or QoSContract(),
            qc=QualityControl(),
        )
    )
    result = runner.run(
        RunRequest(
            task="Fix add so the tests pass.",
            workspace_root=workspace,
            trace_path=trace_path,
            verification_command=command,
        )
    )
    return result, workspace, trace_path


def test_complete_one_task(tmp_path: Path) -> None:
    result, workspace, trace_path = run_session(tmp_path, ScriptedProvider(complete_turns()))

    assert result.state is SessionState.COMPLETED
    assert result.verification.outcome is VerificationOutcome.PASSED
    assert result.changed_paths == ("src/arithmetic.py",)
    assert "return left + right" in (workspace / "src" / "arithmetic.py").read_text()
    events = read_trace(trace_path)
    assert events[-2]["payload"]["state"] == "completed"
    assert events[-1]["kind"] == "qc_result"
    assert events[-1]["payload"]["terminal_event_hash"] == events[-2]["event_hash"]
    assert {event["kind"] for event in events} >= {
        "provider_turn",
        "tool_requested",
        "policy_decision",
        "tool_result",
        "verification_result",
    }


def test_observe_failure_and_correct(tmp_path: Path) -> None:
    command = [sys.executable, "-m", "pytest", "-q"]
    turns = (
        ProviderTurn(tool_calls=(ToolCall("wrong", "apply_patch", {"patch": WRONG_PATCH}),)),
        ProviderTurn(tool_calls=(ToolCall("failed-test", "run_command", {"argv": command}),)),
        ProviderTurn(
            tool_calls=(ToolCall("correct", "apply_patch", {"patch": CORRECT_MULTIPLICATION}),)
        ),
        ProviderTurn(text="Finished.", completion_claimed=True),
    )
    result, _workspace, trace_path = run_session(tmp_path, ScriptedProvider(turns))

    assert result.state is SessionState.COMPLETED
    events = read_trace(trace_path)
    command_results = [
        event["payload"]
        for event in events
        if event["kind"] == "tool_result" and event["payload"]["name"] == "run_command"
    ]
    assert command_results[0]["data"]["exit_code"] != 0
    assert result.initial_workspace_digest != result.final_workspace_digest


def test_reject_path_escape(tmp_path: Path) -> None:
    turns = (
        ProviderTurn(tool_calls=(ToolCall("escape", "read_file", {"path": "../outside.txt"}),)),
    )
    result, _workspace, trace_path = run_session(tmp_path, ScriptedProvider(turns))

    assert result.state is SessionState.BLOCKED
    events = read_trace(trace_path)
    decisions = [event["payload"] for event in events if event["kind"] == "policy_decision"]
    assert decisions[-1]["decision"] == "deny"


def test_reject_unapproved_command(tmp_path: Path) -> None:
    turns = (
        ProviderTurn(tool_calls=(ToolCall("command", "run_command", {"argv": ["git", "status"]}),)),
    )
    result, _workspace, _trace_path = run_session(tmp_path, ScriptedProvider(turns))

    assert result.state is SessionState.BLOCKED


def test_completion_claim_triggers_current_verification(tmp_path: Path) -> None:
    turns = (
        ProviderTurn(text="Done.", completion_claimed=True),
        ProviderTurn(tool_calls=(ToolCall("fix", "apply_patch", {"patch": CORRECT_PATCH}),)),
        ProviderTurn(text="Done now.", completion_claimed=True),
    )
    result, _workspace, trace_path = run_session(tmp_path, ScriptedProvider(turns))

    assert result.state is SessionState.COMPLETED
    outcomes = [
        event["payload"]["outcome"]
        for event in read_trace(trace_path)
        if event["kind"] == "verification_result"
    ]
    assert outcomes == ["failed", "passed"]


def test_qos_turn_limit_stops_the_run(tmp_path: Path) -> None:
    def read_turn(call_id: str) -> ProviderTurn:
        return ProviderTurn(
            tool_calls=(ToolCall(call_id, "read_file", {"path": "src/arithmetic.py"}),)
        )

    provider = ScriptedProvider((read_turn("one"), read_turn("two"), read_turn("three")))
    result, _workspace, trace_path = run_session(tmp_path, provider, qos=QoSContract(max_turns=2))

    assert result.state is SessionState.FAILED
    assert result.reason == "qos: maximum model turns reached"
    assert any(event["kind"] == "qos_limit" for event in read_trace(trace_path))


def test_qos_tool_limit_stops_inside_a_turn(tmp_path: Path) -> None:
    provider = ScriptedProvider(
        (
            ProviderTurn(
                tool_calls=(
                    ToolCall("one", "read_file", {"path": "src/arithmetic.py"}),
                    ToolCall("two", "read_file", {"path": "tests/test_arithmetic.py"}),
                )
            ),
        )
    )
    result, _workspace, trace_path = run_session(
        tmp_path, provider, qos=QoSContract(max_tool_calls=1)
    )

    assert result.state is SessionState.FAILED
    assert result.reason == "qos: maximum tool calls reached"
    assert any(event["kind"] == "qos_limit" for event in read_trace(trace_path))


def test_qos_operation_timeout_is_recorded(tmp_path: Path) -> None:
    slow_command = (sys.executable, "-c", "import time; time.sleep(1)")
    provider = ScriptedProvider(
        (ProviderTurn(tool_calls=(ToolCall("slow", "run_command", {"argv": list(slow_command)}),)),)
    )
    verification_command = (sys.executable, "-m", "pytest", "-q")
    result, _workspace, trace_path = run_session(
        tmp_path,
        provider,
        qos=QoSContract(operation_timeout_seconds=0.05),
        allowed_commands=(verification_command, slow_command),
    )

    assert result.state is SessionState.FAILED
    qos_events = [event for event in read_trace(trace_path) if event["kind"] == "qos_limit"]
    assert qos_events[-1]["payload"]["reason"] == "operation timeout"


def test_provider_failure_is_typed(tmp_path: Path) -> None:
    result, _workspace, trace_path = run_session(tmp_path, FailingProvider())

    assert result.state is SessionState.FAILED
    assert result.reason == "provider failed"
    assert any(event["kind"] == "provider_failed" for event in read_trace(trace_path))


def test_provider_retry_limit_is_enforced(tmp_path: Path) -> None:
    provider = RetryOnceProvider()
    result, _workspace, trace_path = run_session(
        tmp_path, provider, qos=QoSContract(provider_retries=1)
    )

    assert result.state is SessionState.COMPLETED
    retries = [event for event in read_trace(trace_path) if event["kind"] == "provider_retry"]
    assert len(retries) == 1


def test_trace_tamper_fails_readback(tmp_path: Path) -> None:
    result = run_self_check(tmp_path)
    trace_path = Path(result.trace_ref)
    lines = trace_path.read_text(encoding="utf-8").splitlines()
    first = json.loads(lines[0])
    first["payload"]["task"] = "tampered"
    lines[0] = json.dumps(first, sort_keys=True, separators=(",", ":"))
    trace_path.write_text("\n".join(lines) + "\n", encoding="utf-8")

    with pytest.raises(TraceIntegrityError, match="event hash"):
        read_trace(trace_path)
