"""Shared constants and helpers."""

from __future__ import annotations

import shlex
from pathlib import Path

MARKER = "rmppp-cn"

# Repository layout (the package lives one level below the repository root).
HERE = Path(__file__).resolve().parent.parent
FONTS_TEMPLATE = HERE / "fonts.conf.in"
BUILD_DIR = HERE / ".build"
BUILT_CONF = BUILD_DIR / "fonts.conf"

# Paths on the tablet, relative to root's home directory.
REMOTE_CONFIG = ".config/fontconfig/fonts.conf"
REMOTE_FONT_DIR = ".local/share/fonts"
DEMO_STATE = ".config/rmppp-cn/demo"
LIBRARY = ".local/share/remarkable/xochitl"

DEFAULT_RMPPP = "rmppp"
USB_HOST = "10.11.99.1"


class RmpppCnError(RuntimeError):
    """A user-facing failure; printed without a traceback."""


def q(value: str) -> str:
    """Quote a string for /bin/sh."""
    return shlex.quote(value)
