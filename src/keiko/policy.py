from __future__ import annotations

from dataclasses import dataclass
from pathlib import Path, PurePosixPath

from keiko.util import digest_value


class PolicyDenied(RuntimeError):
    pass


@dataclass(frozen=True)
class SessionPolicy:
    workspace_root: Path
    readable_paths: tuple[str, ...]
    writable_paths: tuple[str, ...]
    allowed_commands: tuple[tuple[str, ...], ...]
    forwarded_environment: tuple[str, ...] = ()

    @property
    def root(self) -> Path:
        return self.workspace_root.resolve(strict=True)

    @property
    def digest(self) -> str:
        return digest_value(
            {
                "workspace_root": str(self.root),
                "readable_paths": list(self.readable_paths),
                "writable_paths": list(self.writable_paths),
                "allowed_commands": [list(item) for item in self.allowed_commands],
                "forwarded_environment": list(self.forwarded_environment),
            }
        )

    def resolve_path(self, value: str, *, write: bool = False) -> Path:
        raw = Path(value)
        if raw.is_absolute() or not value or ".." in raw.parts:
            raise PolicyDenied(f"Path is outside the workspace policy: {value!r}")

        candidate = (self.root / raw).resolve(strict=False)
        if not candidate.is_relative_to(self.root):
            raise PolicyDenied(f"Path escapes the workspace: {value!r}")

        relative = PurePosixPath(candidate.relative_to(self.root).as_posix())
        rules = self.writable_paths if write else self.readable_paths
        if not any(_matches_prefix(relative, rule) for rule in rules):
            mode = "write" if write else "read"
            raise PolicyDenied(f"Path is not authorized for {mode}: {value!r}")
        return candidate

    def authorize_command(self, argv: tuple[str, ...]) -> None:
        if argv not in self.allowed_commands:
            raise PolicyDenied(f"Command is not authorized: {list(argv)!r}")


def _matches_prefix(path: PurePosixPath, rule: str) -> bool:
    normalized_rule = PurePosixPath(rule)
    return path == normalized_rule or normalized_rule in path.parents
