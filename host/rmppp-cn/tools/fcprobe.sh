#!/bin/sh
# Measure the font requests xochitl sends to fontconfig, using fcprobe.c.
#
#   host/rmppp-cn/tools/fcprobe.sh                 # auto-discover the tablet, build, measure, restore
#   host/rmppp-cn/tools/fcprobe.sh --host 192.0.2.2
#   host/rmppp-cn/tools/fcprobe.sh --so /path/to/fcprobe.so     # reuse a cross-compiled probe
#
# It temporarily disables the rmppp-cn fontconfig rules (otherwise the logged
# pattern already contains the injected CJK family), restarts xochitl with the
# probe preloaded, captures the requests, and restores everything on exit.
#
# Build: uses aarch64-linux-gnu-gcc if present, otherwise a Lima VM
# (PMPPP_VM, default rmppp-build). --so skips the build entirely.
set -eu

HERE=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd)
ROOT=$(dirname "$HERE")
RMPPP=${RMPPP:-rmppp}
VM=${PMPPP_VM:-rmppp-build}
HOST=
SO=
KEEP_DEMO=0
KEEP_PROBE=0
LOG=

usage() {
    cat <<EOF
usage: host/rmppp-cn/tools/fcprobe.sh [options]

  --host HOST     tablet address (default: rmppp sh --scan)
  --so PATH       use this prebuilt aarch64 fcprobe.so (skips the build)
  --vm NAME       Lima VM used to cross-compile (default: \$PMPPP_VM or rmppp-build)
  --log PATH      save the raw probe log here (default: .build/fcprobe.log)
  --keep-demo     keep the Chinese test entry afterwards
  --keep-probe    keep fcprobe.so and its log on the tablet
  -h, --help      this text

Needs: rmppp, rmppp-cn, and either aarch64-linux-gnu-gcc or limactl+gcc.
EOF
}

while [ $# -gt 0 ]; do
    case "$1" in
        --host) HOST=${2:?missing value}; shift 2 ;;
        --so) SO=${2:?missing value}; shift 2 ;;
        --vm) VM=${2:?missing value}; shift 2 ;;
        --log) LOG=${2:?missing value}; shift 2 ;;
        --keep-demo) KEEP_DEMO=1; shift ;;
        --keep-probe) KEEP_PROBE=1; shift ;;
        -h|--help) usage; exit 0 ;;
        *) echo "fcprobe: unknown option: $1" >&2; usage >&2; exit 2 ;;
    esac
done

say() { printf '%s\n' "$*"; }
fail() { echo "fcprobe: $*" >&2; exit 1; }

# ---------------------------------------------------------------------------
# tablet address
# ---------------------------------------------------------------------------

if [ -z "$HOST" ]; then
    hosts=$("$RMPPP" sh --scan 2>/dev/null | awk '$2 == "unlocked" { print $1 }' || true)
    if printf '%s\n' "$hosts" | grep -qx '10.11.99.1'; then
        HOST=10.11.99.1
    else
        HOST=$(printf '%s\n' "$hosts" | head -n 1)
    fi
    [ -n "$HOST" ] || fail "没有找到平板；请按电源键唤醒，或用 --host 指定"
fi
say "tablet      $HOST"

rs() { "$RMPPP" sh --host "$HOST" "$@"; }
rs_push() { "$RMPPP" push --host "$HOST" "$1" "$2"; }

HOME_DEV=$(rs 'cat /etc/passwd' | awk -F: '$1 == "root" { print $6 }')
[ -n "$HOME_DEV" ] || fail "无法确定平板上 root 的家目录"
CFG="$HOME_DEV/.config/fontconfig/fonts.conf"
CFG_OFF="$CFG.fcprobe-off"
DROPIN=/etc/systemd/system/xochitl.service.d/99-fcprobe.conf
DEMO_STATE="$HOME_DEV/.config/rmppp-cn/demo"

# ---------------------------------------------------------------------------
# build the probe
# ---------------------------------------------------------------------------

build_probe() {
    [ -n "$SO" ] && [ -f "$SO" ] && return 0
    mkdir -p "$ROOT/.build"
    SO="$ROOT/.build/fcprobe.so"
    if command -v aarch64-linux-gnu-gcc >/dev/null 2>&1; then
        say "build       aarch64-linux-gnu-gcc"
        aarch64-linux-gnu-gcc -shared -fPIC -O2 -o "$SO" "$HERE/fcprobe.c" -ldl
    elif command -v limactl >/dev/null 2>&1; then
        say "build       lima VM $VM"
        limactl copy "$HERE/fcprobe.c" "$VM:/tmp/fcprobe.c" >/dev/null
        limactl shell "$VM" -- gcc -shared -fPIC -O2 -o /tmp/fcprobe.so /tmp/fcprobe.c -ldl
        limactl copy "$VM:/tmp/fcprobe.so" "$SO" >/dev/null
    else
        fail "需要 aarch64-linux-gnu-gcc 或 limactl；也可以用 --so 指定已编译好的探针"
    fi
}
build_probe

# ---------------------------------------------------------------------------
# state + restore
# ---------------------------------------------------------------------------

DEMO_ADDED=0
CONFIG_MOVED=0
PREPARED=0

cleanup() {
    set +e
    if [ "$DEMO_ADDED" = 1 ] && [ "$KEEP_DEMO" = 0 ]; then
        ( cd "$ROOT" && ./rmppp-cn demo remove -H "$HOST" --no-restart >/dev/null 2>&1 )
    fi
    if [ "$CONFIG_MOVED" = 1 ]; then
        rs "mv -f '$CFG_OFF' '$CFG'" >/dev/null 2>&1
    fi
    if [ "$PREPARED" = 1 ]; then
        rs "rm -f $DROPIN
systemctl daemon-reload
systemctl reset-failed xochitl 2>/dev/null || true
systemctl restart xochitl" >/dev/null 2>&1
        if [ "$KEEP_PROBE" = 0 ]; then
            rs "rm -f '$HOME_DEV/fcprobe.so' '$HOME_DEV/fcprobe.log'" >/dev/null 2>&1
        fi
        say "restore     config back, probe drop-in removed, xochitl restarted"
    fi
}
trap cleanup EXIT INT TERM

# ---------------------------------------------------------------------------
# prepare: Chinese text on the shelf, raw (unfixed) fontconfig
# ---------------------------------------------------------------------------

if rs "[ -f '$DEMO_STATE' ] && echo yes || echo no" | grep -q yes; then
    say "demo        already present"
else
    say "demo        adding Chinese test entry"
    ( cd "$ROOT" && ./rmppp-cn demo add -H "$HOST" --no-restart >/dev/null )
    DEMO_ADDED=1
fi

if rs "[ -f '$CFG' ] && echo yes || echo no" | grep -q yes; then
    rs "mv '$CFG' '$CFG_OFF'"
    CONFIG_MOVED=1
    say "config      temporarily disabled (measuring the raw request)"
fi

say "probe       pushing $(basename "$SO")"
rs_push "$SO" "$HOME_DEV/" >/dev/null

rs "mkdir -p /etc/systemd/system/xochitl.service.d
printf '[Service]\nEnvironment=LD_PRELOAD=%s\nEnvironment=FCPROBE_LOG=%s\n' \
  '$HOME_DEV/fcprobe.so' '$HOME_DEV/fcprobe.log' > $DROPIN
rm -f '$HOME_DEV/fcprobe.log'
systemctl daemon-reload
systemctl reset-failed xochitl 2>/dev/null || true
systemctl restart xochitl" >/dev/null
PREPARED=1

i=0
while [ "$i" -lt 30 ]; do
    [ "$(rs 'systemctl is-active xochitl 2>/dev/null' || true)" = active ] && break
    i=$((i + 1))
    sleep 1
done
sleep 10

LOG=${LOG:-$ROOT/.build/fcprobe.log}
mkdir -p "$(dirname "$LOG")"
rs "cat '$HOME_DEV/fcprobe.log'" > "$LOG" || fail "没有读到探针日志（界面可能没有重绘）"

# ---------------------------------------------------------------------------
# analyse
# ---------------------------------------------------------------------------

total=$(wc -l < "$LOG" | tr -d ' ')
matches=$(grep -c '^\[match\]' "$LOG" || true)
sorts=$(grep -c '^\[sort\]' "$LOG" || true)
zh=$(grep -c 'lang=zh' "$LOG" || true)
charsets=$(grep -c 'charset=[0-9]' "$LOG" || true)

sample=$(grep -m 1 '^\[sort\]' "$LOG" | sed 's/^\[sort\] //; s/ | lang=.*//' || true)
sample_head=$(printf '%s' "$sample" | cut -d, -f1-4)

cjk_list=$(rs 'fc-list :lang=zh family' | cut -d, -f1 | sort -u)
cjk=$(printf '%s\n' "$cjk_list" | tr '\n' ' ')
cjk_present=no
while IFS= read -r family; do
    [ -n "$family" ] || continue
    case "$sample" in
        *"$family"*) cjk_present=yes ;;
    esac
done <<EOF
$cjk_list
EOF

say ""
say "== measurement"
say "calls       match=$matches sort=$sorts total=$total"
say "lang=zh     $zh"
say "charset>=0  $charsets"
say "first sort  ${sample_head:-<none>}"
say "cjk fonts   ${cjk:-none}"
say "cjk in list $cjk_present"
say "raw log     $LOG"
say ""
if [ "$zh" = 0 ] && [ "$charsets" = 0 ] && [ "$cjk_present" = no ]; then
    say "结论：界面既没有标记中文（无 lang=zh），也没有带字符集；它请求的候选族列表"
    say "      里没有设备已安装的中文字体，fontconfig 因此返回 Noto Sans（无汉字），"
    say "      界面直接用它绘制 → 方块。修复只能改族列表顺序（prepend CJK 族）。"
else
    say "结论：请求中包含语言/字符集或候选列表里已有中文字体，见上面的统计。"
fi
