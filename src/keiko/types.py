from __future__ import annotations

from dataclasses import dataclass, field
from enum import StrEnum
from pathlib import Path
from typing import Any


class SessionState(StrEnum):
    CREATED = "created"
    RUNNING = "running"
    WAITING_FOR_USER = "waiting_for_user"
    BLOCKED = "blocked"
    FAILED = "failed"
    COMPLETED = "completed"


class VerificationOutcome(StrEnum):
    NOT_RUN = "not_run"
    PASSED = "passed"
    FAILED = "failed"
    INCONCLUSIVE = "inconclusive"


@dataclass(frozen=True)
class ToolCall:
    call_id: str
    name: str
    arguments: dict[str, Any]

    def as_dict(self) -> dict[str, Any]:
        return {"call_id": self.call_id, "name": self.name, "arguments": self.arguments}


@dataclass(frozen=True)
class ToolResult:
    call_id: str
    name: str
    ok: bool
    data: dict[str, Any] = field(default_factory=dict)
    error_code: str | None = None
    error_message: str | None = None

    def as_dict(self) -> dict[str, Any]:
        return {
            "call_id": self.call_id,
            "name": self.name,
            "ok": self.ok,
            "data": self.data,
            "error_code": self.error_code,
            "error_message": self.error_message,
        }


@dataclass(frozen=True)
class ProviderTurn:
    text: str = ""
    tool_calls: tuple[ToolCall, ...] = ()
    completion_claimed: bool = False

    def as_dict(self) -> dict[str, Any]:
        return {
            "text": self.text,
            "tool_calls": [item.as_dict() for item in self.tool_calls],
            "completion_claimed": self.completion_claimed,
        }


@dataclass(frozen=True)
class ProviderContext:
    task: str
    turn: int
    remaining_turns: int
    remaining_tool_calls: int
    observations: tuple[ToolResult, ...]

    def as_dict(self) -> dict[str, Any]:
        return {
            "task": self.task,
            "turn": self.turn,
            "remaining_turns": self.remaining_turns,
            "remaining_tool_calls": self.remaining_tool_calls,
            "observations": [item.as_dict() for item in self.observations],
        }


@dataclass(frozen=True)
class VerificationRecord:
    outcome: VerificationOutcome = VerificationOutcome.NOT_RUN
    command: tuple[str, ...] = ()
    exit_code: int | None = None
    output: str = ""
    output_truncated: bool = False
    duration_ms: int = 0
    workspace_digest: str | None = None

    def as_dict(self) -> dict[str, Any]:
        return {
            "outcome": self.outcome.value,
            "command": list(self.command),
            "exit_code": self.exit_code,
            "output": self.output,
            "output_truncated": self.output_truncated,
            "duration_ms": self.duration_ms,
            "workspace_digest": self.workspace_digest,
        }


@dataclass(frozen=True)
class RunRequest:
    task: str
    workspace_root: Path
    trace_path: Path
    verification_command: tuple[str, ...]


@dataclass(frozen=True)
class RunResult:
    session_id: str
    state: SessionState
    reason: str
    initial_workspace_digest: str
    final_workspace_digest: str
    turn_count: int
    tool_call_count: int
    changed_paths: tuple[str, ...]
    verification: VerificationRecord
    policy_digest: str
    qos_digest: str
    qc_digest: str
    trace_ref: str

    def as_dict(self) -> dict[str, Any]:
        return {
            "session_id": self.session_id,
            "state": self.state.value,
            "reason": self.reason,
            "initial_workspace_digest": self.initial_workspace_digest,
            "final_workspace_digest": self.final_workspace_digest,
            "turn_count": self.turn_count,
            "tool_call_count": self.tool_call_count,
            "changed_paths": list(self.changed_paths),
            "verification": self.verification.as_dict(),
            "policy_digest": self.policy_digest,
            "qos_digest": self.qos_digest,
            "qc_digest": self.qc_digest,
            "trace_ref": self.trace_ref,
        }
