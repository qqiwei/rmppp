"""Terminal output helpers (colours only when stdout is a TTY)."""

from __future__ import annotations

import os
import sys

_COLOR = sys.stdout.isatty() and "NO_COLOR" not in os.environ


def _paint(code: str, text: str) -> str:
    return f"\033[{code}m{text}\033[0m" if _COLOR else text


def say(message: str = "") -> None:
    print(message)


def ok(message: str) -> None:
    print(f"  {_paint('32', 'ok')}  {message}")


def warn(message: str) -> None:
    print(f"  {_paint('33', 'warn')}  {message}")


def info(message: str) -> None:
    print(f"  ..  {message}")


def die(message: str) -> "None":
    print(f"rmppp-cn: {message}", file=sys.stderr)
    raise SystemExit(1)
