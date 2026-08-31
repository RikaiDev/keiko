from __future__ import annotations

import shutil
import subprocess
import sys
from pathlib import Path

REPOSITORY_ROOT = Path(__file__).resolve().parents[1]
CHECKER = REPOSITORY_ROOT / "scripts" / "check_readme_status.py"


def test_repository_readme_matches_slice_status() -> None:
    result = run_checker(REPOSITORY_ROOT, "--check")

    assert result.returncode == 0, result.stdout
    assert "README milestone status is current." in result.stdout


def test_stale_readme_fails_closed(tmp_path: Path) -> None:
    root = copy_documentation(tmp_path)
    readme_path = root / "README.md"
    readme_path.write_text(
        readme_path.read_text(encoding="utf-8").replace("VS-001A", "VS-000Z", 1),
        encoding="utf-8",
    )

    result = run_checker(root, "--check")

    assert result.returncode == 1
    assert "README milestone status is stale." in result.stdout
    assert "README expected" in result.stdout


def test_write_changes_only_the_managed_block(tmp_path: Path) -> None:
    root = copy_documentation(tmp_path)
    readme_path = root / "README.md"
    original = readme_path.read_text(encoding="utf-8")
    start_marker = "<!-- keiko:milestone:start -->"
    end_marker = "<!-- keiko:milestone:end -->"
    start = original.index(start_marker)
    end = original.index(end_marker) + len(end_marker)
    prefix = original[:start]
    suffix = original[end:]
    readme_path.write_text(
        original[:start] + start_marker + "\nstale\n" + end_marker + original[end:],
        encoding="utf-8",
    )

    write_result = run_checker(root, "--write")
    updated = readme_path.read_text(encoding="utf-8")
    check_result = run_checker(root, "--check")

    assert write_result.returncode == 0, write_result.stdout
    assert check_result.returncode == 0, check_result.stdout
    assert updated.startswith(prefix)
    assert updated.endswith(suffix)
    assert "stale" not in updated


def copy_documentation(destination: Path) -> Path:
    root = destination / "repository"
    slice_root = root / "docs" / "vertical-slices"
    slice_root.mkdir(parents=True)
    shutil.copy2(REPOSITORY_ROOT / "README.md", root / "README.md")
    for path in (REPOSITORY_ROOT / "docs" / "vertical-slices").glob("*.md"):
        shutil.copy2(path, slice_root / path.name)
    return root


def run_checker(root: Path, mode: str) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        (sys.executable, str(CHECKER), "--root", str(root), mode),
        cwd=REPOSITORY_ROOT,
        check=False,
        capture_output=True,
        text=True,
    )
