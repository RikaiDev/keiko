from __future__ import annotations

from collections.abc import Sequence
from typing import Protocol

from keiko.types import ProviderContext, ProviderTurn


class ProviderFailure(RuntimeError):
    pass


class Provider(Protocol):
    @property
    def name(self) -> str: ...

    def next_turn(self, context: ProviderContext) -> ProviderTurn: ...


class ScriptedProvider:
    def __init__(self, turns: Sequence[ProviderTurn], *, name: str = "scripted") -> None:
        self._turns = tuple(turns)
        self._index = 0
        self._name = name

    @property
    def name(self) -> str:
        return self._name

    def next_turn(self, context: ProviderContext) -> ProviderTurn:
        del context
        if self._index >= len(self._turns):
            raise ProviderFailure("Scripted provider has no remaining turn")
        turn = self._turns[self._index]
        self._index += 1
        return turn


class FailingProvider:
    name = "failing"

    def next_turn(self, context: ProviderContext) -> ProviderTurn:
        del context
        raise ProviderFailure("Provider failed before returning a normalized response")
