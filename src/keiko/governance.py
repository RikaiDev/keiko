from __future__ import annotations

import time
from dataclasses import dataclass
from typing import Any, ClassVar

from keiko.types import RunResult, SessionState, VerificationOutcome
from keiko.util import digest_value


class QoSLimitExceeded(RuntimeError):
    pass


@dataclass(frozen=True)
class QoSContract:
    max_turns: int = 8
    max_tool_calls: int = 16
    timeout_seconds: float = 60.0
    operation_timeout_seconds: float = 10.0
    max_context_bytes: int = 65_536
    max_output_bytes: int = 16_384
    provider_retries: int = 0

    @property
    def digest(self) -> str:
        return digest_value(
            {
                "max_turns": self.max_turns,
                "max_tool_calls": self.max_tool_calls,
                "timeout_seconds": self.timeout_seconds,
                "operation_timeout_seconds": self.operation_timeout_seconds,
                "max_context_bytes": self.max_context_bytes,
                "max_output_bytes": self.max_output_bytes,
                "provider_retries": self.provider_retries,
            }
        )


class Budget:
    def __init__(self, contract: QoSContract) -> None:
        self.contract = contract
        self.started_at = time.monotonic()
        self.turn_count = 0
        self.tool_call_count = 0

    def start_turn(self) -> None:
        self._check_time()
        if self.turn_count >= self.contract.max_turns:
            raise QoSLimitExceeded("maximum model turns reached")
        self.turn_count += 1

    def start_tool_call(self) -> None:
        self._check_time()
        if self.tool_call_count >= self.contract.max_tool_calls:
            raise QoSLimitExceeded("maximum tool calls reached")
        self.tool_call_count += 1

    @property
    def remaining_turns(self) -> int:
        return max(self.contract.max_turns - self.turn_count, 0)

    @property
    def remaining_tool_calls(self) -> int:
        return max(self.contract.max_tool_calls - self.tool_call_count, 0)

    def _check_time(self) -> None:
        if time.monotonic() - self.started_at > self.contract.timeout_seconds:
            raise QoSLimitExceeded("session timeout reached")


class QualityControl:
    _contract: ClassVar[dict[str, object]] = {
        "version": 1,
        "checks": [
            "trace_hash_chain",
            "trace_sequence",
            "legal_state_transition",
            "completed_requires_verified_digest",
            "qc_result_binds_terminal_event",
        ],
    }

    @property
    def digest(self) -> str:
        return digest_value(self._contract)

    def validate_transition(self, source: SessionState, target: SessionState) -> None:
        allowed = {
            SessionState.CREATED: {SessionState.RUNNING},
            SessionState.RUNNING: {
                SessionState.WAITING_FOR_USER,
                SessionState.BLOCKED,
                SessionState.FAILED,
                SessionState.COMPLETED,
            },
        }
        if target not in allowed.get(source, set()):
            raise ValueError(f"Illegal session transition: {source.value} -> {target.value}")

    def validate_result(self, result: RunResult, events: list[dict[str, Any]]) -> None:
        if not events or events[0].get("kind") != "session_created":
            raise ValueError("Trace does not start with session_created")
        if events[-1].get("kind") != "session_finished":
            raise ValueError("Trace does not end with session_finished")
        if result.state is SessionState.COMPLETED:
            if result.verification.outcome is not VerificationOutcome.PASSED:
                raise ValueError("Completed session lacks passing verification")
            if result.verification.workspace_digest != result.final_workspace_digest:
                raise ValueError("Completed session verification is stale")

    def validate_final_trace(self, events: list[dict[str, Any]]) -> None:
        if len(events) < 2 or events[-2].get("kind") != "session_finished":
            raise ValueError("Final trace lacks a terminal session event")
        qc_event = events[-1]
        if qc_event.get("kind") != "qc_result":
            raise ValueError("Final trace lacks a QC result")
        payload = qc_event.get("payload")
        if not isinstance(payload, dict) or payload.get("status") != "passed":
            raise ValueError("Final QC result did not pass")
        if payload.get("terminal_event_hash") != events[-2].get("event_hash"):
            raise ValueError("QC result does not bind the terminal event")
