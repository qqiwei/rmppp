"""Probing and controlling xochitl on the tablet."""

from __future__ import annotations

from .common import REMOTE_FONT_DIR, RmpppCnError, q
from .transport import Transport
from .ui import die, ok

PROBE_SCRIPT = """\
set -u
H=$(awk -F: '$1=="root"{print $6}' /etc/passwd 2>/dev/null)
[ -n "${H:-}" ] || H=/home/root
echo "home=$H"
echo "uid=$(id -u 2>/dev/null || echo '?')"
if [ -x /usr/bin/xochitl ]; then echo "xochitl=1"; else echo "xochitl=0"; fi
echo "active=$(systemctl is-active xochitl 2>/dev/null || true)"
# Baseline match: ignore our user config (and FONTCONFIG_FILE) on purpose.
sans=$(env -u FONTCONFIG_FILE XDG_CONFIG_HOME=/tmp/.rmppp-cn-probe \
  fc-match -f '%{family[0]}\\n' sans-serif 2>/dev/null | head -n 1)
echo "sans=$sans"
cjk=$(fc-list :lang=zh family 2>/dev/null | cut -d, -f1 | sort -u | tr '\\n' '|')
echo "cjk=$cjk"
if [ -d "$H/.local/share/remarkable/xochitl" ]; then echo "library=1"; else echo "library=0"; fi
if command -v fc-cache >/dev/null 2>&1; then echo "fccache=1"; else echo "fccache=0"; fi
printf 'version='
fc-match --version 2>/dev/null | head -n 1
"""


def probe(transport: Transport) -> dict:
    out = transport.sh(PROBE_SCRIPT, label="探测设备")
    values: dict[str, object] = {}
    for line in out.splitlines():
        if "=" in line:
            key, _, value = line.partition("=")
            values[key] = value.strip()
    if not values.get("home"):
        raise RmpppCnError("无法读取平板环境")
    values["cjk_list"] = [f.strip() for f in str(values.get("cjk", "")).split("|") if f.strip()]
    return values


def require_root(data: dict) -> None:
    if data.get("uid") != "0":
        die("需要以 root 登录平板（SSH 用户为 root）")
    if data.get("xochitl") != "1":
        die("设备上没有 /usr/bin/xochitl，这不像是 reMarkable")


def match_family(transport: Transport, home: str, query: str) -> str:
    out = transport.sh(
        f"env -u FONTCONFIG_FILE HOME={q(home)} "
        f"fc-match -f '%{{family[0]}}\\n' {q(query)} 2>/dev/null | head -n 1",
        check=False,
        label="fc-match",
    )
    return out.strip()


def restart_ui(transport: Transport, home: str) -> tuple[bool, str]:
    out = transport.sh(
        "systemctl reset-failed xochitl 2>/dev/null || true\n"
        "systemctl restart xochitl\n"
        "i=0\n"
        "while [ $i -lt 30 ]; do\n"
        '  [ "$(systemctl is-active xochitl 2>/dev/null)" = active ] && break\n'
        "  i=$((i+1)); sleep 1\n"
        "done\n"
        "echo \"active=$(systemctl is-active xochitl 2>/dev/null)\"\n"
        "pid=$(pidof xochitl 2>/dev/null)\n"
        "if [ -n \"$pid\" ]; then\n"
        "  F=$(tr '\\0' '\\n' < /proc/$pid/environ 2>/dev/null | sed -n 's/^FONTCONFIG_FILE=//p')\n"
        '  echo "envfont=${F:-}"\n'
        "fi",
        check=False,
        label="重启界面",
    )
    values = dict(line.split("=", 1) for line in out.splitlines() if "=" in line)
    return values.get("active") == "active", values.get("envfont", "")


def upload_font(transport: Transport, home: str, path) -> None:
    if not path.is_file():
        die(f"字体文件不存在：{path}")
    remote_dir = f"{home}/{REMOTE_FONT_DIR}"
    transport.sh(f"mkdir -p {q(remote_dir)}", label="mkdir")
    transport.push(path, remote_dir + "/")
    transport.sh(
        f"fc-cache -f {q(remote_dir)} >/dev/null 2>&1 || true",
        check=False,
        label="fc-cache",
    )
    ok(f"字体已上传：{remote_dir}/{path.name}")
