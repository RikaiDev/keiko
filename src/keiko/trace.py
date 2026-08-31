from __future__ import annotations

import json
from pathlib import Path
from typing import Any

from keiko.util import canonical_json, digest_value


class TraceIntegrityError(RuntimeError):
    pass


class TraceWriter:
    def __init__(self, path: Path) -> None:
        self.path = path
        self.path.parent.mkdir(parents=True, exist_ok=True)
        self._sequence = 0
        self._previous_hash = "0" * 64
        self.path.write_text("", encoding="utf-8")

    def append(self, kind: str, payload: dict[str, Any]) -> dict[str, Any]:
        self._sequence += 1
        body = {
            "sequence": self._sequence,
            "kind": kind,
            "payload": payload,
            "previous_hash": self._previous_hash,
        }
        event_hash = digest_value(body)
        event = {**body, "event_hash": event_hash}
        with self.path.open("a", encoding="utf-8") as stream:
            stream.write(canonical_json(event))
            stream.write("\n")
            stream.flush()
        self._previous_hash = event_hash
        return event


def read_trace(path: Path) -> list[dict[str, Any]]:
    events: list[dict[str, Any]] = []
    previous_hash = "0" * 64
    for expected_sequence, line in enumerate(path.read_text(encoding="utf-8").splitlines(), 1):
        raw = json.loads(line)
        if not isinstance(raw, dict):
            raise TraceIntegrityError("Trace event is not an object")
        event = dict(raw)
        if event.get("sequence") != expected_sequence:
            raise TraceIntegrityError("Trace sequence is not contiguous")
        if event.get("previous_hash") != previous_hash:
            raise TraceIntegrityError("Trace hash chain is broken")
        event_hash = event.pop("event_hash", None)
        if event_hash != digest_value(event):
            raise TraceIntegrityError("Trace event hash is invalid")
        event["event_hash"] = event_hash
        previous_hash = str(event_hash)
        events.append(event)
    return events
