"""Command line interface and the user-facing commands."""

from __future__ import annotations

import argparse
import os
import time
from pathlib import Path

from . import __version__
from .common import DEFAULT_RMPPP, HERE, MARKER, REMOTE_CONFIG, RmpppCnError, q
from .config import (load_template, pick_cjk_family, prepend_families,
                     render_conf, write_generated)
from .demo import DEMO_DOC_NAME, DEMO_FOLDER_NAME
from .demo import add as demo_add
from .demo import ids as demo_ids
from .demo import remove as demo_remove
from .device import (match_family, probe, require_root, restart_ui,
                     upload_font)
from .transport import Transport, resolve_host
from .ui import die, info, ok, say, warn


def make_transport(args) -> tuple[Transport, str, str]:
    host, source = resolve_host(args.rmppp, args.host)
    return Transport(args.rmppp, host, args.password), host, source


def install(args) -> None:
    template = load_template()
    transport, host, source = make_transport(args)
    say(f"目标        {host}（来自 {source}）")

    data = probe(transport)
    require_root(data)
    home = str(data["home"])
    remote = f"{home}/{REMOTE_CONFIG}"

    if args.font:
        upload_font(transport, home, Path(args.font).expanduser())
        data = probe(transport)

    ui = str(data.get("sans") or "sans-serif")
    cjk = pick_cjk_family(data["cjk_list"], ui)
    if not cjk:
        die("设备上没有含汉字字形的字体。用 --font 上传一份，或先装好中文字体再运行")
    text = render_conf(template, cjk, ui)
    families = prepend_families(text)
    local = write_generated(text)
    say(f"生成配置    {local.relative_to(HERE)}（{ui} -> {cjk}）")

    current = transport.read(remote)
    if current is not None and MARKER not in current:
        stamp = time.strftime("%Y%m%d-%H%M%S")
        backup = f"{remote}.bak-{stamp}"
        if not args.dry_run:
            transport.sh(f"cp {q(remote)} {q(backup)}", label="备份原配置")
        warn(f"已有非 rmppp-cn 的 fonts.conf，已备份为 {backup}")

    if current == text:
        info("设备上的 fonts.conf 已是最新（跳过推送）")
    else:
        info(f"推送 {local.relative_to(HERE)} -> {remote}")
        transport.push(local, remote, dry_run=args.dry_run)

    if args.dry_run:
        info("dry run：跳过自检、重启和测试条目")
        if args.demo:
            demo_add(transport, home, no_restart=True, dry_run=True)
        return

    got = match_family(transport, home, "sans-serif:lang=zh")
    if got and got.lower() in (f.lower() for f in families):
        ok(f'fc-match "sans-serif:lang=zh" -> {got}')
    else:
        die(
            f'自检失败：fc-match 返回 "{got or "?"}"，不在 {families} 里。\n'
            "说明这台设备没有读取用户级 fontconfig 配置。请检查 HOME、"
            "FONTCONFIG_FILE，或把 status 的输出贴到 issue 里。"
        )

    if args.demo:
        demo_add(transport, home, no_restart=True, dry_run=False)

    if not args.no_restart:
        info("重启界面")
        active, envfont = restart_ui(transport, home)
        if active:
            ok("xochitl 已恢复运行")
        else:
            warn("xochitl 不是 active，请检查平板")
        if envfont:
            warn(f"FONTCONFIG_FILE 仍被别处设置：{envfont}")

    say()
    say("界面里的中文现在应该正常显示了。")
    if args.demo:
        say(f"书架上已放置测试条目（{DEMO_FOLDER_NAME} / {DEMO_DOC_NAME}），")
        say("用 `rmppp-cn demo remove` 删除。")
    else:
        say("可用 `rmppp-cn demo add` 在书架上放一个中文测试条目。")


def uninstall(args) -> None:
    transport, host, source = make_transport(args)
    say(f"目标        {host}（来自 {source}）")
    data = probe(transport)
    require_root(data)
    home = str(data["home"])
    remote = f"{home}/{REMOTE_CONFIG}"

    current = transport.read(remote)
    if current is None:
        info("设备上没有 fonts.conf")
    elif MARKER not in current:
        warn(f"{remote} 不是 rmppp-cn 创建的，保留不动")
    else:
        if not args.dry_run:
            transport.sh(f"rm -f {q(remote)}", label="删除配置")
        ok(f"已删除 {remote}")

    demo_remove(transport, home, no_restart=True, dry_run=args.dry_run)

    if not args.dry_run:
        info("重启界面")
        active, envfont = restart_ui(transport, home)
        if active:
            ok("xochitl 已恢复运行")
        if envfont:
            warn(f"FONTCONFIG_FILE 仍被别处设置：{envfont}")

        got = match_family(transport, home, "sans-serif:lang=zh")
        say(f'  卸载后：fc-match "sans-serif:lang=zh" -> {got or "?"}')


def status(args) -> None:
    transport, host, source = make_transport(args)
    data = probe(transport)
    home = str(data["home"])
    say(f"tablet      {host}（来自 {source}）")
    say(f"xochitl     {data.get('active', '?')}")
    say(f"home        {home}")
    say(f"sans-serif  {data.get('sans', '?')}")
    families = data["cjk_list"]
    say(f"cjk fonts   {', '.join(families) if families else 'none found'}")
    ui = str(data.get("sans") or "sans-serif")
    cjk = pick_cjk_family(families, ui)
    say(f"template    fonts.conf.in -> {ui} / {cjk or '无中文字体'}")

    config = transport.read(f"{home}/{REMOTE_CONFIG}")
    if config is None:
        say("config      未安装")
    elif MARKER in config:
        say(f"config      {home}/{REMOTE_CONFIG}（rmppp-cn 管理）")
    else:
        say(f"config      {home}/{REMOTE_CONFIG}（非 rmppp-cn 创建）")

    for query in ("sans-serif:lang=zh", "serif:lang=zh", data.get("sans") or "sans-serif"):
        say(f'  fc-match {query:<28} -> {match_family(transport, home, query) or "?"}')

    demo = demo_ids(transport, home)
    say(f"demo        {'present' if demo.get('doc') else 'none'}")

    envfont = transport.sh(
        "pid=$(pidof xochitl 2>/dev/null); "
        "[ -n \"$pid\" ] && tr '\\0' '\\n' < /proc/$pid/environ | sed -n 's/^FONTCONFIG_FILE=//p'",
        check=False,
    ).strip()
    if envfont:
        say(f"note        xochitl 带有 FONTCONFIG_FILE={envfont}")


def fonts(args) -> None:
    transport, host, source = make_transport(args)
    data = probe(transport)
    families = data["cjk_list"]
    if not families:
        say(f"{host} 上没有含汉字字形的字体")
        return
    for family in families:
        say(family)
    say()
    say(f"默认 sans-serif：{data.get('sans', '?')}")


# --------------------------------------------------------------------------- #
# CLI
# --------------------------------------------------------------------------- #


def common(parser: argparse.ArgumentParser) -> None:
    parser.add_argument("-H", "--host", default=None,
                        help="平板地址；省略时用 `rmppp sh --scan` 自动发现")
    parser.add_argument("--rmppp", dest="rmppp",
                        default=os.environ.get("RMPPP", DEFAULT_RMPPP),
                        help=f"rmppp 可执行文件（默认 {DEFAULT_RMPPP}）")
    parser.add_argument("-p", "--password",
                        help="传给 rmppp 的密码（等价于 RMPPP_PASS）")
    parser.add_argument("-n", "--dry-run", action="store_true", help="只显示将要做的改动")


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(
        prog="rmppp-cn",
        description="reMarkable Paper Pro 中文支持。",
        epilog="文档：https://github.com/qqiwei/rmppp",
    )
    parser.add_argument("-V", "--version", action="version", version=f"rmppp-cn {__version__}")
    sub = parser.add_subparsers(dest="command", required=True)

    p_install = sub.add_parser("install", help="生成并推送 fonts.conf，重启界面")
    common(p_install)
    p_install.add_argument("--font", help="上传一份中文字体（设备没有中文字体时）")
    p_install.add_argument("--demo", action="store_true", help="同时放置中文测试条目")
    p_install.add_argument("--no-restart", action="store_true", help="不重启 xochitl")
    p_install.set_defaults(func=install)

    p_status = sub.add_parser("status", help="查看字体匹配和设备状态")
    common(p_status)
    p_status.set_defaults(func=status)

    p_uninstall = sub.add_parser("uninstall", help="删除配置和测试条目")
    common(p_uninstall)
    p_uninstall.set_defaults(func=uninstall)

    p_fonts = sub.add_parser("fonts", help="列出设备上的中文字体")
    common(p_fonts)
    p_fonts.set_defaults(func=fonts)

    p_demo = sub.add_parser("demo", help="添加/删除中文测试条目")
    demo_sub = p_demo.add_subparsers(dest="demo_command", required=True)
    p_add = demo_sub.add_parser("add", help="添加测试条目")
    common(p_add)
    p_add.add_argument("--no-restart", action="store_true")
    p_add.set_defaults(func=lambda a: demo_cmd(a, add=True))
    p_remove = demo_sub.add_parser("remove", help="删除测试条目")
    common(p_remove)
    p_remove.add_argument("--no-restart", action="store_true")
    p_remove.set_defaults(func=lambda a: demo_cmd(a, add=False))

    args = parser.parse_args(argv)
    try:
        args.func(args)
        return 0
    except RmpppCnError as exc:
        die(str(exc))
        return 1
    except KeyboardInterrupt:
        say()
        return 130


def demo_cmd(args, *, add: bool) -> None:
    transport, host, source = make_transport(args)
    say(f"目标        {host}（来自 {source}）")
    data = probe(transport)
    require_root(data)
    home = str(data["home"])
    if add:
        demo_add(transport, home, no_restart=args.no_restart, dry_run=args.dry_run)
    else:
        demo_remove(transport, home, no_restart=args.no_restart, dry_run=args.dry_run)
