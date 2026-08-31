from __future__ import annotations

import argparse
import json
from pathlib import Path

from keiko.self_check import run_self_check
from keiko.types import SessionState


def build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(prog="keiko")
    subparsers = parser.add_subparsers(dest="command", required=True)
    self_check = subparsers.add_parser(
        "self-check", help="Run the deterministic VS-001A harness loop"
    )
    self_check.add_argument(
        "--run-dir",
        type=Path,
        help="Keep the disposable workspace and trace in this empty directory",
    )
    self_check.add_argument("--json", action="store_true", help="Print the compact result as JSON")
    return parser


def main(argv: list[str] | None = None) -> int:
    arguments = build_parser().parse_args(argv)
    if arguments.command != "self-check":
        raise AssertionError("argparse returned an unsupported command")
    result = run_self_check(arguments.run_dir)
    if arguments.json:
        print(json.dumps(result.as_dict(), ensure_ascii=False, indent=2, sort_keys=True))
    else:
        print(f"state: {result.state.value}")
        print(f"reason: {result.reason}")
        print(f"trace: {result.trace_ref}")
    return 0 if result.state is SessionState.COMPLETED else 1
