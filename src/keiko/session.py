from __future__ import annotations

import hashlib
import uuid
from dataclasses import dataclass

from keiko.governance import Budget, QoSContract, QoSLimitExceeded, QualityControl
from keiko.policy import SessionPolicy
from keiko.provider import Provider, ProviderFailure
from keiko.tools import ToolRuntime
from keiko.trace import TraceWriter, read_trace
from keiko.types import (
    ProviderContext,
    ProviderTurn,
    RunRequest,
    RunResult,
    SessionState,
    ToolCall,
    ToolResult,
    VerificationOutcome,
    VerificationRecord,
)
from keiko.util import canonical_json
from keiko.workspace import workspace_digest


@dataclass(frozen=True)
class SessionDependencies:
    provider: Provider
    policy: SessionPolicy
    qos: QoSContract
    qc: QualityControl


class SessionRunner:
    def __init__(self, dependencies: SessionDependencies) -> None:
        self.dependencies = dependencies

    def run(self, request: RunRequest) -> RunResult:
        if request.workspace_root.resolve(strict=True) != self.dependencies.policy.root:
            raise ValueError("Run request workspace does not match the resolved policy")

        session_id = uuid.uuid4().hex
        trace = TraceWriter(request.trace_path)
        budget = Budget(self.dependencies.qos)
        runtime = ToolRuntime(self.dependencies.policy, self.dependencies.qos)
        initial_digest = workspace_digest(request.workspace_root)
        state = SessionState.CREATED
        observations: list[ToolResult] = []
        changed_paths: set[str] = set()
        verification = VerificationRecord()

        trace.append(
            "session_created",
            {
                "session_id": session_id,
                "task": request.task,
                "workspace_digest": initial_digest,
                "policy_digest": self.dependencies.policy.digest,
                "qos_digest": self.dependencies.qos.digest,
                "qc_digest": self.dependencies.qc.digest,
                "provider": self.dependencies.provider.name,
            },
        )
        state = self._transition(trace, state, SessionState.RUNNING, "session started")

        while True:
            try:
                budget.start_turn()
            except QoSLimitExceeded as error:
                trace.append("qos_limit", {"reason": str(error)})
                return self._finish(
                    trace=trace,
                    session_id=session_id,
                    state=state,
                    target=SessionState.FAILED,
                    reason=f"qos: {error}",
                    initial_digest=initial_digest,
                    budget=budget,
                    changed_paths=changed_paths,
                    verification=verification,
                )

            context = ProviderContext(
                task=request.task,
                turn=budget.turn_count,
                remaining_turns=budget.remaining_turns,
                remaining_tool_calls=budget.remaining_tool_calls,
                observations=tuple(observations),
            )
            context_payload = context.as_dict()
            context_bytes = canonical_json(context_payload).encode("utf-8")
            if len(context_bytes) > self.dependencies.qos.max_context_bytes:
                trace.append(
                    "qos_limit",
                    {"reason": "maximum context bytes reached", "bytes": len(context_bytes)},
                )
                return self._finish(
                    trace=trace,
                    session_id=session_id,
                    state=state,
                    target=SessionState.FAILED,
                    reason="qos: maximum context bytes reached",
                    initial_digest=initial_digest,
                    budget=budget,
                    changed_paths=changed_paths,
                    verification=verification,
                )
            trace.append(
                "context_built",
                {
                    "turn": budget.turn_count,
                    "digest": hashlib.sha256(context_bytes).hexdigest(),
                    "bytes": len(context_bytes),
                },
            )

            try:
                provider_turn = self._next_provider_turn(trace, context)
            except ProviderFailure as error:
                trace.append("provider_failed", {"reason": str(error)})
                return self._finish(
                    trace=trace,
                    session_id=session_id,
                    state=state,
                    target=SessionState.FAILED,
                    reason="provider failed",
                    initial_digest=initial_digest,
                    budget=budget,
                    changed_paths=changed_paths,
                    verification=verification,
                )

            trace.append("provider_turn", provider_turn.as_dict())
            if provider_turn.tool_calls:
                try:
                    blocked_result = self._execute_calls(
                        trace,
                        runtime,
                        budget,
                        provider_turn.tool_calls,
                        observations,
                        changed_paths,
                    )
                except QoSLimitExceeded as error:
                    trace.append("qos_limit", {"reason": str(error)})
                    return self._finish(
                        trace=trace,
                        session_id=session_id,
                        state=state,
                        target=SessionState.FAILED,
                        reason=f"qos: {error}",
                        initial_digest=initial_digest,
                        budget=budget,
                        changed_paths=changed_paths,
                        verification=verification,
                    )
                if blocked_result is not None:
                    return self._finish(
                        trace=trace,
                        session_id=session_id,
                        state=state,
                        target=SessionState.BLOCKED,
                        reason=blocked_result.error_message or "policy denied a required action",
                        initial_digest=initial_digest,
                        budget=budget,
                        changed_paths=changed_paths,
                        verification=verification,
                    )
                continue

            if provider_turn.completion_claimed:
                try:
                    verification, verification_result = self._verify(
                        trace, runtime, budget, request.verification_command
                    )
                except QoSLimitExceeded as error:
                    trace.append("qos_limit", {"reason": str(error)})
                    return self._finish(
                        trace=trace,
                        session_id=session_id,
                        state=state,
                        target=SessionState.FAILED,
                        reason=f"qos: {error}",
                        initial_digest=initial_digest,
                        budget=budget,
                        changed_paths=changed_paths,
                        verification=verification,
                    )
                observations.append(verification_result)
                if verification.outcome is VerificationOutcome.PASSED:
                    return self._finish(
                        trace=trace,
                        session_id=session_id,
                        state=state,
                        target=SessionState.COMPLETED,
                        reason="verification passed",
                        initial_digest=initial_digest,
                        budget=budget,
                        changed_paths=changed_paths,
                        verification=verification,
                    )
                continue

            return self._finish(
                trace=trace,
                session_id=session_id,
                state=state,
                target=SessionState.FAILED,
                reason="provider returned no tool call or completion claim",
                initial_digest=initial_digest,
                budget=budget,
                changed_paths=changed_paths,
                verification=verification,
            )

    def _execute_calls(
        self,
        trace: TraceWriter,
        runtime: ToolRuntime,
        budget: Budget,
        calls: tuple[ToolCall, ...],
        observations: list[ToolResult],
        changed_paths: set[str],
    ) -> ToolResult | None:
        for call in calls:
            budget.start_tool_call()
            trace.append("tool_requested", call.as_dict())
            result = runtime.execute(call)
            decision = _policy_decision(result)
            trace.append(
                "policy_decision",
                {
                    "call_id": call.call_id,
                    "tool": call.name,
                    "decision": decision,
                    "reason": result.error_message if decision != "allow" else None,
                },
            )
            trace.append("tool_result", result.as_dict())
            if result.error_code == "qos_timeout":
                trace.append(
                    "qos_limit",
                    {"reason": "operation timeout", "tool_call_id": call.call_id},
                )
            observations.append(result)
            raw_changed = result.data.get("changed_paths", [])
            if isinstance(raw_changed, list):
                changed_paths.update(item for item in raw_changed if isinstance(item, str))
            if decision == "deny":
                return result
        return None

    def _next_provider_turn(self, trace: TraceWriter, context: ProviderContext) -> ProviderTurn:
        retry_count = 0
        while True:
            try:
                return self.dependencies.provider.next_turn(context)
            except ProviderFailure as error:
                if retry_count >= self.dependencies.qos.provider_retries:
                    raise
                retry_count += 1
                trace.append(
                    "provider_retry",
                    {"attempt": retry_count, "reason": str(error)},
                )

    def _verify(
        self,
        trace: TraceWriter,
        runtime: ToolRuntime,
        budget: Budget,
        command: tuple[str, ...],
    ) -> tuple[VerificationRecord, ToolResult]:
        budget.start_tool_call()
        call = ToolCall(
            call_id=f"verification-{budget.tool_call_count}",
            name="run_command",
            arguments={"argv": list(command), "cwd": "."},
        )
        trace.append("verification_started", {"command": list(command)})
        result = runtime.execute(call)
        trace.append(
            "policy_decision",
            {
                "call_id": call.call_id,
                "tool": call.name,
                "decision": "deny" if result.error_code == "policy_denied" else "allow",
                "reason": result.error_message if result.error_code == "policy_denied" else None,
            },
        )
        digest = workspace_digest(self.dependencies.policy.root)
        outcome = (
            VerificationOutcome.PASSED
            if result.ok and result.data.get("exit_code") == 0
            else VerificationOutcome.FAILED
        )
        stdout = result.data.get("stdout", "")
        stderr = result.data.get("stderr", "")
        record = VerificationRecord(
            outcome=outcome,
            command=command,
            exit_code=result.data.get("exit_code")
            if isinstance(result.data.get("exit_code"), int)
            else None,
            output=f"{stdout}{stderr}",
            output_truncated=bool(result.data.get("truncated", False)),
            duration_ms=int(result.data.get("duration_ms", 0)),
            workspace_digest=digest,
        )
        trace.append("verification_result", record.as_dict())
        return record, result

    def _finish(
        self,
        *,
        trace: TraceWriter,
        session_id: str,
        state: SessionState,
        target: SessionState,
        reason: str,
        initial_digest: str,
        budget: Budget,
        changed_paths: set[str],
        verification: VerificationRecord,
    ) -> RunResult:
        final_digest = workspace_digest(self.dependencies.policy.root)
        if target is SessionState.COMPLETED and verification.workspace_digest != final_digest:
            target = SessionState.FAILED
            reason = "workspace changed after verification"
        state = self._transition(trace, state, target, reason)
        trace.append(
            "session_finished",
            {
                "state": state.value,
                "reason": reason,
                "final_workspace_digest": final_digest,
                "verification": verification.as_dict(),
            },
        )
        result = RunResult(
            session_id=session_id,
            state=state,
            reason=reason,
            initial_workspace_digest=initial_digest,
            final_workspace_digest=final_digest,
            turn_count=budget.turn_count,
            tool_call_count=budget.tool_call_count,
            changed_paths=tuple(sorted(changed_paths)),
            verification=verification,
            policy_digest=self.dependencies.policy.digest,
            qos_digest=self.dependencies.qos.digest,
            qc_digest=self.dependencies.qc.digest,
            trace_ref=str(trace.path),
        )
        events = read_trace(trace.path)
        self.dependencies.qc.validate_result(result, events)
        trace.append(
            "qc_result",
            {
                "status": "passed",
                "contract_digest": self.dependencies.qc.digest,
                "terminal_event_hash": events[-1]["event_hash"],
            },
        )
        self.dependencies.qc.validate_final_trace(read_trace(trace.path))
        return result

    def _transition(
        self,
        trace: TraceWriter,
        source: SessionState,
        target: SessionState,
        reason: str,
    ) -> SessionState:
        self.dependencies.qc.validate_transition(source, target)
        trace.append(
            "state_transition",
            {"from": source.value, "to": target.value, "reason": reason},
        )
        return target


def _policy_decision(result: ToolResult) -> str:
    if result.error_code == "policy_denied":
        return "deny"
    if result.error_code in {"invalid_arguments", "unknown_tool"}:
        return "not_evaluated"
    return "allow"
