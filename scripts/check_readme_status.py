from __future__ import annotations

import argparse
import difflib
import re
from dataclasses import dataclass
from pathlib import Path

START_MARKER = "<!-- keiko:milestone:start -->"
END_MARKER = "<!-- keiko:milestone:end -->"
MILESTONE_PATTERN = re.compile(
    r"^\|\s*(VS-\d{3}[A-Z])\s*\|\s*(Implemented|Pending)\s*\|\s*(.+?)\s*\|$"
)


class DocumentationContractError(RuntimeError):
    pass


@dataclass(frozen=True)
class Milestone:
    milestone_id: str
    status: str
    boundary: str
    contract_path: Path


def collect_milestones(root: Path) -> list[Milestone]:
    slice_root = root / "docs" / "vertical-slices"
    milestones: list[Milestone] = []
    seen: set[str] = set()
    for contract_path in sorted(slice_root.glob("*.md")):
        for line in contract_path.read_text(encoding="utf-8").splitlines():
            match = MILESTONE_PATTERN.match(line)
            if match is None:
                continue
            milestone_id, status, boundary = match.groups()
            if milestone_id in seen:
                raise DocumentationContractError(f"Duplicate milestone: {milestone_id}")
            seen.add(milestone_id)
            milestones.append(
                Milestone(
                    milestone_id=milestone_id,
                    status=status,
                    boundary=boundary,
                    contract_path=contract_path.relative_to(root),
                )
            )
    if not milestones:
        raise DocumentationContractError("No milestone rows found in slice contracts")
    return sorted(milestones, key=lambda item: item.milestone_id)


def render_block(milestones: list[Milestone]) -> str:
    pending_seen = False
    for milestone in milestones:
        if milestone.status == "Pending":
            pending_seen = True
        elif pending_seen:
            raise DocumentationContractError(
                f"Implemented milestone follows a pending milestone: {milestone.milestone_id}"
            )
    implemented = [item for item in milestones if item.status == "Implemented"]
    pending = [item for item in milestones if item.status == "Pending"]
    if not implemented:
        raise DocumentationContractError("No implemented milestone is recorded")

    current = implemented[-1]
    next_milestone = pending[0] if pending else None
    lines = [START_MARKER, "## Current milestone", "", _render_line("Implemented", current)]
    if next_milestone is not None:
        lines.append(_render_line("Next", next_milestone))
    lines.append(END_MARKER)
    return "\n".join(lines)


def managed_block(readme: str) -> str:
    if readme.count(START_MARKER) != 1 or readme.count(END_MARKER) != 1:
        raise DocumentationContractError("README must contain one milestone marker pair")
    start = readme.find(START_MARKER)
    end = readme.find(END_MARKER)
    if start < 0 or end < 0 or end < start:
        raise DocumentationContractError("README milestone markers are missing or out of order")
    return readme[start : end + len(END_MARKER)]


def replace_managed_block(readme: str, expected: str) -> str:
    current = managed_block(readme)
    return readme.replace(current, expected, 1)


def check(root: Path, *, write: bool) -> bool:
    readme_path = root / "README.md"
    readme = readme_path.read_text(encoding="utf-8")
    expected = render_block(collect_milestones(root))
    current = managed_block(readme)
    if current == expected:
        print("README milestone status is current.")
        return True
    if write:
        readme_path.write_text(replace_managed_block(readme, expected), encoding="utf-8")
        print("Updated the README milestone block.")
        return True
    print("README milestone status is stale.")
    print(
        "\n".join(
            difflib.unified_diff(
                current.splitlines(),
                expected.splitlines(),
                fromfile="README current",
                tofile="README expected",
                lineterm="",
            )
        )
    )
    return False


def build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser()
    parser.add_argument("--root", type=Path, default=Path.cwd())
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--check", action="store_true")
    mode.add_argument("--write", action="store_true")
    return parser


def main() -> int:
    arguments = build_parser().parse_args()
    try:
        return 0 if check(arguments.root.resolve(), write=arguments.write) else 1
    except (DocumentationContractError, OSError) as error:
        print(f"Documentation contract error: {error}")
        return 2


def _render_line(label: str, milestone: Milestone) -> str:
    target = milestone.contract_path.as_posix()
    return f"{label}: [{milestone.milestone_id}]({target}) — {milestone.boundary}"


if __name__ == "__main__":
    raise SystemExit(main())
