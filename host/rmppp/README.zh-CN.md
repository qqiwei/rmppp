# rmppp — reMarkable Paper Pro 的统一命令

`rmppp` 把平板暴露的两条通道合并成一个可执行文件：

- **SSH/rsync**：交互 shell、文件推送、USB 开关 Wi-Fi 上的 SSH。
- **USB 网页接口**：列出文档、上传 PDF/EPUB、导出 PDF/rmdoc。
- **xochitl 文件夹对象**：网页接口没有 `mkdir`，所以建目录走 SSH。
- **两栏对比 TUI**（`rmppp books`）：把设备书库和本地目录配对，支持双向
  拷贝，并按文件大小给出方向建议。

平板固定使用 USB 地址 `10.11.99.1`；平板上不运行服务，也不安装任何东西。

## 安装

需要 Rust、OpenSSH、`rsync` 和 `curl`。

```sh
cargo install --path host/rmppp
# 或者
cargo install --git git@github.com:qqiwei/rmppp.git rmppp
```

Cargo 默认把可执行文件装到 `~/.cargo/bin`。旧的 `rmpp` / `rmpp-sh` /
`rmpp-web` 二进制和 `RMPP_*` 变量都已停用；删掉旧软链接，重装一次 `rmppp`。

## 命令

### SSH 和 rsync

```sh
rmppp sh                              # 交互式 ssh
rmppp sh 'uname -a'                   # 执行一条远程命令
rmppp sh --host 192.0.2.2 'id'
rmppp sh --scan                       # 探测平板并打印结果
rmppp sh --scan=all --through=wifi    # 局域网上所有 dropbear 主机

rmppp push ./app /home/root/app/      # rsync 推送文件或目录
rmppp push ./app /home/root/app/ --delete --dry-run

rmppp wifi --on                       # 通过 USB 打开 Wi-Fi 上的 SSH
rmppp wifi --off
```

`--through=usb|wifi|auto` 选择传输方式（默认 `auto`：先 USB，再缓存的 Wi-Fi
地址，最后扫局域网）。`--host` 跳过探测。`--through` 和 `--host` 互斥。

### 网页接口

```sh
rmppp list                            # 根目录，只列一层；显示 ID、TYPE、MODIFIED、NAME
rmppp list _books_epub                # 设备路径，只列一层
rmppp list <guid>
rmppp list --recursive                # 递归进入文件夹
rmppp list --sort name                # 同级排序（默认按修改时间，新的在前）
rmppp list --recursive --json         # 带合成 Path 的平铺树

rmppp upload book.pdf                 # 根目录
rmppp upload book.pdf _books_epub     # 已存在的文件夹
rmppp upload ./library _books_epub    # 递归上传；缺失目录自动创建

rmppp download _books_epub/七杀简史            # 写成 七杀简史.pdf
rmppp download _books_epub _downloads         # 递归导出
rmppp download <guid> --format rmdoc          # 原始笔记本归档
```

人类可读的 `list` 会显示设备 `ModifiedClient` 时间（本地时区）；同级按
`--sort modified`（新的在前，默认）、`name`、`type` 或 `id` 排序；
`--json` 保留设备载荷（`--recursive` 时补上 `Path`）给脚本用，顺序相同。

### 文件夹

```sh
rmppp mkdir _books_epub/2026           # 自动创建父目录
rmppp mkdir _books_epub/2026 --dry-run
```

xochitl 里的文件夹是 `<uuid>.metadata`（`type: CollectionType`）、一个
`parent`、空的 `.content` 和 `.local`。网页接口没有对应端点，所以
`rmppp mkdir` 通过 SSH 直接写这些对象，并重启一次 xochitl 让目录出现在列表里。
`rmppp upload` 发现目标目录不存在时会自动调用它。

### 书库对比

```sh
rmppp books ~/Books                      # 设备根目录 对 本地目录
RMPPP_BOOKS_ROOT=~/Books rmppp books     # 用环境变量指定本地目录
rmppp books ~/Books --device _books_epub # 只对比设备上的某个目录
rmppp books ~/Books --indent 2 --cache-ttl 60
```

`books` 打开左右对齐的两栏：左边是设备，右边是本地目录。只显示 PDF/EPUB；
本地的 `X.epub` 会对应设备上转换后的 `X.pdf`，两者占同一行。目录只用于导航，
不参与对比。

| 按键 | 动作 |
| --- | --- |
| `←` / `→` | 切换当前栏 |
| `↑` / `↓` | 在父级、同级、子级之间移动 |
| `enter` | 折叠/展开目录（首次展开时才加载） |
| `ctrl+←` | 把选中文件从本地拷贝到设备 |
| `ctrl+→` | 把选中文件从设备拷贝到本地 |
| `ctrl+d` 两次 | 删除当前栏的选中文件（3 秒内确认） |
| `r` | 清空缓存并重新加载 |
| `q` / `esc` | 退出 |

两侧都是 PDF 但大小不同时，两栏中间的黄色箭头给出拷贝方向：较大的文件视为
源，箭头指向接收的一侧。真实拷贝发生后箭头变绿，并保持真实的覆盖方向。设备
端大小和批注数量通过 SSH 读 xochitl 已存好的 `<uuid>.pdf` 和 `<uuid>/*.rm`，
每个展开的目录只发一次批量请求；不会碰网页导出接口的响应头，因为该固件上的
HEAD/Range 请求会卡住它唯一的 worker。

### 带批注的文档

设备上有 `.rm` 笔迹的文档会在设备栏显示 `✎`。这种行对比的是 rmdoc 包内容
（PDF 加全部笔迹）与本地 `X.rmdoc` 的大小，而不是 PDF 大小；没有批注的文档
仍按 PDF 大小比较。对带批注的文档按 `ctrl+→` 会保存三个文件：

- `X.rmdoc`：完整包（PDF + 所有笔迹层，对比时用的就是它）；
- `X.pdf`：从包里解出来的原始 PDF；
- `X.annotated.pdf`：由 `rmppp` 内置的 rmdocs（MIT）Rust 移植自动渲染：V6
  页面解析、相同的画笔模型和页面合并逻辑，输出与 rmdocs 3.5.3 一致的页面、
  尺寸和笔迹，不依赖 Python、uv 或 cairo。内置渲染器读不了压缩包时，才按顺序
  回退到外部转换器：`rmdocs`（直接安装或用 `uv run --with rmdocs`）、
  `remarquee`、`rmconvert`/`rmconvert.sh`。它是旁挂文件，不会单独成行。

rmdoc 只能从设备取；`ctrl+←` 会拒绝上传 rmdoc，因为网页接口只接受 PDF/EPUB。
带批注的 PDF 不需要额外安装转换器；`rmdocs`、`remarquee` 或 `rmconvert.sh`
只作为回退选项。

目录按需加载：只有展开过的目录才会请求，并在 `--cache-ttl` 秒内复用缓存
（默认 30；`0` 表示不复用）。未展开的目录不做对比。设备端删除通过 SSH 在
xochitl 仓库里执行 `rm` 并重启 xochitl；本地删除直接删文件。

## 设备路径和 GUID

- 路径**大小写敏感**，用 `/` 分隔（`Books` 和 `books` 是两个目录）。
- 形如 UUID 的参数按设备 ID；其它按路径。名字唯一时可以只写名字，否则用完整
  路径或 GUID。
- 下载设备文件夹时会递归导出，并保留相对目录结构；本地目标默认是当前目录。

## 密码与环境变量

平板的 SSH 密码在 设置 → 帮助 → 版权和许可 里。

```text
RMPPP_PASS          给 askpass 助手用的密码
RMPPP_PASS_FILE     密码文件（默认 ~/.config/rmppp/ssh.pass）
RMPPP_TRUST_LAN     1 = 信任局域网扫描到的主机，不再询问
RMPPP_LAN_SCAN      覆盖 lan-scan 可执行文件（默认 PATH 上的 lan-scan）
RMPPP_BOOKS_ROOT    `rmppp books` 默认的本地根目录
```

密码通过 askpass 助手交给 `ssh`，不进入 argv。Wi-Fi 地址缓存和 askpass 助手
放在 `~/.cache/rmppp`。

## 网页接口的限制

| 操作 | 端点 |
| --- | --- |
| 列根目录 / 文件夹 | `GET /documents/`、`GET /documents/{guid}` |
| 上传 PDF/EPUB | `POST /upload` |
| 导出 PDF | `GET /download/{guid}/pdf` |
| 原始笔记本归档 | `GET /download/{guid}/rmdoc`（固件 ≥ 3.9） |
| 建目录/改名/移动/删除 | **无端点** |

- 上传落在“最后列出的文件夹”里；`rmppp upload` 会处理好。
- EPUB 由设备转换。上传后工具最多轮询 60 秒等新文档出现。
- PDF 下载是导出：标注会扁平化进页面，不是可编辑的 PDF 批注对象；
  `--format rmdoc` 返回原始笔记本归档：原 PDF、每页 `.rm` 笔迹和元数据。它
  不是能直接打开的 PDF，而是无损副本，适合备份、重新导入平板，或用 `rmc`
  一类工具转换。
- 网页接口没有认证，只适合 USB 线。

## 开发

```sh
make check
cargo test -p rmppp
```

`tests/sh_cli.rs` 覆盖 SSH 动词；`tests/web_cli.rs` 会起一个 mock USB 网页接口，
测试上传、下载、路径解析和 `mkdir`。

## 许可证

MIT，见 [LICENSE](../../LICENSE)。与 reMarkable 官方无关。
