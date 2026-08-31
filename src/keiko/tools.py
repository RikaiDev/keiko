from __future__ import annotations

import hashlib
import os
import subprocess
import time
from pathlib import Path
from typing import Any

from keiko.governance import QoSContract
from keiko.policy import PolicyDenied, SessionPolicy
from keiko.types import ToolCall, ToolResult
from keiko.util import bounded_text
from keiko.workspace import workspace_digest


class ToolRuntime:
    def __init__(self, policy: SessionPolicy, qos: QoSContract) -> None:
        self.policy = policy
        self.qos = qos

    def execute(self, call: ToolCall) -> ToolResult:
        try:
            if call.name == "read_file":
                return self._read_file(call)
            if call.name == "apply_patch":
                return self._apply_patch(call)
            if call.name == "run_command":
                return self._run_command(call)
            if call.name == "git_diff":
                return self._git_diff(call)
            return _failure(call, "unknown_tool", f"Unknown tool: {call.name}")
        except PolicyDenied as error:
            return _failure(call, "policy_denied", str(error))
        except (TypeError, ValueError) as error:
            return _failure(call, "invalid_arguments", str(error))
        except OSError as error:
            return _failure(call, "tool_error", str(error))

    def _read_file(self, call: ToolCall) -> ToolResult:
        relative = _required_string(call.arguments, "path")
        path = self.policy.resolve_path(relative)
        content = path.read_text(encoding="utf-8")
        bounded, truncated = bounded_text(content, self.qos.max_output_bytes)
        return ToolResult(
            call_id=call.call_id,
            name=call.name,
            ok=True,
            data={
                "path": relative,
                "content": bounded,
                "content_digest": hashlib.sha256(content.encode("utf-8")).hexdigest(),
                "truncated": truncated,
            },
        )

    def _apply_patch(self, call: ToolCall) -> ToolResult:
        patch = _required_string(call.arguments, "patch")
        changed_paths = _patch_paths(patch)
        if not changed_paths:
            raise ValueError("Patch does not name a workspace file")
        resolved = {path: self.policy.resolve_path(path, write=True) for path in changed_paths}
        completed = _run_process(
            ("git", "apply", "--whitespace=nowarn", "-"),
            cwd=self.policy.root,
            timeout=self.qos.operation_timeout_seconds,
            max_output_bytes=self.qos.max_output_bytes,
            input_text=patch,
        )
        if completed["exit_code"] != 0:
            return ToolResult(
                call_id=call.call_id,
                name=call.name,
                ok=False,
                data=completed,
                error_code="patch_failed",
                error_message="git apply rejected the patch",
            )
        digests = {
            path: hashlib.sha256(resolved[path].read_bytes()).hexdigest()
            for path in changed_paths
            if resolved[path].is_file()
        }
        return ToolResult(
            call_id=call.call_id,
            name=call.name,
            ok=True,
            data={**completed, "changed_paths": sorted(changed_paths), "file_digests": digests},
        )

    def _run_command(self, call: ToolCall) -> ToolResult:
        raw_argv = call.arguments.get("argv")
        if (
            not isinstance(raw_argv, list)
            or not raw_argv
            or not all(isinstance(item, str) for item in raw_argv)
        ):
            raise TypeError("argv must be a non-empty list of strings")
        argv = tuple(raw_argv)
        self.policy.authorize_command(argv)
        raw_cwd = call.arguments.get("cwd", ".")
        if not isinstance(raw_cwd, str):
            raise TypeError("cwd must be a string")
        cwd = self.policy.root if raw_cwd == "." else self.policy.resolve_path(raw_cwd)
        completed = _run_process(
            argv,
            cwd=cwd,
            timeout=self.qos.operation_timeout_seconds,
            max_output_bytes=self.qos.max_output_bytes,
            environment=self._command_environment(),
        )
        timed_out = bool(completed["timed_out"])
        return ToolResult(
            call_id=call.call_id,
            name=call.name,
            ok=completed["exit_code"] == 0 and not timed_out,
            data=completed,
            error_code=(
                "qos_timeout"
                if timed_out
                else None
                if completed["exit_code"] == 0
                else "command_failed"
            ),
            error_message=(
                "Command exceeded the operation timeout"
                if timed_out
                else None
                if completed["exit_code"] == 0
                else "Command exited nonzero"
            ),
        )

    def _git_diff(self, call: ToolCall) -> ToolResult:
        raw_path = call.arguments.get("path")
        argv = ["git", "diff", "--no-ext-diff", "--unified=3", "--"]
        if raw_path is not None:
            if not isinstance(raw_path, str):
                raise TypeError("path must be a string")
            resolved = self.policy.resolve_path(raw_path)
            argv.append(resolved.relative_to(self.policy.root).as_posix())
        completed = _run_process(
            tuple(argv),
            cwd=self.policy.root,
            timeout=self.qos.operation_timeout_seconds,
            max_output_bytes=self.qos.max_output_bytes,
        )
        return ToolResult(
            call_id=call.call_id,
            name=call.name,
            ok=completed["exit_code"] == 0,
            data={**completed, "workspace_digest": workspace_digest(self.policy.root)},
            error_code=None if completed["exit_code"] == 0 else "git_diff_failed",
            error_message=None if completed["exit_code"] == 0 else "git diff exited nonzero",
        )

    def _command_environment(self) -> dict[str, str]:
        environment = {"PATH": os.environ.get("PATH", "")}
        for name in self.policy.forwarded_environment:
            if name in os.environ:
                environment[name] = os.environ[name]
        return environment


def _required_string(arguments: dict[str, Any], key: str) -> str:
    value = arguments.get(key)
    if not isinstance(value, str) or not value:
        raise TypeError(f"{key} must be a non-empty string")
    return value


def _patch_paths(patch: str) -> set[str]:
    paths: set[str] = set()
    for line in patch.splitlines():
        if not line.startswith(("--- ", "+++ ")):
            continue
        token = line[4:].split("\t", 1)[0]
        if token == "/dev/null":
            continue
        if token.startswith(("a/", "b/")):
            token = token[2:]
        paths.add(token)
    return paths


def _run_process(
    argv: tuple[str, ...],
    *,
    cwd: Path,
    timeout: float,
    max_output_bytes: int,
    input_text: str | None = None,
    environment: dict[str, str] | None = None,
) -> dict[str, Any]:
    process_environment = environment or {"PATH": os.environ.get("PATH", "")}
    started = time.monotonic()
    try:
        process = subprocess.run(
            argv,
            cwd=cwd,
            input=input_text,
            text=True,
            capture_output=True,
            timeout=timeout,
            check=False,
            env=process_environment,
        )
    except subprocess.TimeoutExpired as error:
        duration_ms = int((time.monotonic() - started) * 1000)
        stdout, stdout_truncated = bounded_text(_timeout_text(error.stdout), max_output_bytes)
        stderr, stderr_truncated = bounded_text(_timeout_text(error.stderr), max_output_bytes)
        return {
            "argv": list(argv),
            "exit_code": None,
            "stdout": stdout,
            "stderr": stderr,
            "duration_ms": duration_ms,
            "timed_out": True,
            "truncated": stdout_truncated or stderr_truncated,
        }
    duration_ms = int((time.monotonic() - started) * 1000)
    stdout, stdout_truncated = bounded_text(process.stdout, max_output_bytes)
    stderr, stderr_truncated = bounded_text(process.stderr, max_output_bytes)
    return {
        "argv": list(argv),
        "exit_code": process.returncode,
        "stdout": stdout,
        "stderr": stderr,
        "duration_ms": duration_ms,
        "timed_out": False,
        "truncated": stdout_truncated or stderr_truncated,
    }


def _timeout_text(value: str | bytes | None) -> str:
    if value is None:
        return ""
    if isinstance(value, bytes):
        return value.decode("utf-8", errors="replace")
    return value


def _failure(call: ToolCall, code: str, message: str) -> ToolResult:
    return ToolResult(
        call_id=call.call_id,
        name=call.name,
        ok=False,
        error_code=code,
        error_message=message,
    )
