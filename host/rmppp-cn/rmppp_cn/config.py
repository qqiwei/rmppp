"""The fonts.conf template: load, render for a device, write the local build."""

from __future__ import annotations

import re
from pathlib import Path

from .common import BUILD_DIR, BUILT_CONF, FONTS_TEMPLATE, MARKER, RmpppCnError


def load_template() -> str:
    if not FONTS_TEMPLATE.is_file():
        raise RmpppCnError(f"仓库里缺少 {FONTS_TEMPLATE.name}（应与脚本放在同一目录）")
    text = FONTS_TEMPLATE.read_text(encoding="utf-8")
    for placeholder in ("@CJK_FAMILY@", "@UI_FAMILY@"):
        if placeholder not in text:
            raise RmpppCnError(f"{FONTS_TEMPLATE.name} 缺少 {placeholder} 占位符")
    if MARKER not in text:
        raise RmpppCnError(f"{FONTS_TEMPLATE.name} 里没有 {MARKER} 标记，拒绝安装")
    return text


def pick_cjk_family(families: list[str], ui_family: str) -> str | None:
    """Choose the family that actually carries Han glyphs."""
    candidates = [f for f in families if f and f.lower() != ui_family.lower()]
    if not candidates:
        candidates = list(families)
    for needle in ("CJK SC", "CJK", " SC", "SC", "Han", "Hei", "Song", "Mincho"):
        for family in candidates:
            if needle.lower() in family.lower():
                return family
    return candidates[0] if candidates else None


def xml_escape(text: str) -> str:
    return text.replace("&", "&amp;").replace("<", "&lt;").replace(">", "&gt;")


def render_conf(template: str, cjk: str, ui: str) -> str:
    return (template
            .replace("@CJK_FAMILY@", xml_escape(cjk))
            .replace("@UI_FAMILY@", xml_escape(ui)))


def write_generated(text: str) -> Path:
    """Write .build/fonts.conf (gitignored); it is what gets pushed."""
    BUILD_DIR.mkdir(parents=True, exist_ok=True)
    BUILT_CONF.write_text(text, encoding="utf-8")
    return BUILT_CONF


def prepend_families(xml: str) -> list[str]:
    """The families the rules put in front, e.g. ["Noto Sans SC"]."""
    found = re.findall(
        r'<edit\s+name="family"\s+mode="prepend"[^>]*>\s*<string>([^<]+)</string>',
        xml,
    )
    return [f.strip() for f in found if f.strip()]
