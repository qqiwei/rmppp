# rmppp

[English](README.md) | **简体中文**

reMarkable Paper Pro 的两个工具，放在同一个仓库里：

| 工具 | 类型 | 作用 |
| --- | --- | --- |
| [`rmppp`](host/rmppp/README.zh-CN.md) | Rust 可执行文件 | 一个命令：SSH/rsync、USB 网页接口、设备文件夹创建、PDF/EPUB 两栏对比 |
| [`rmppp-cn`](docs/rmppp-cn.md) | Python 命令行工具 | 中文支持：按平板已装字体生成 fontconfig 规则、推送并重启界面 |

`rmppp` 的动词分四组：

```sh
rmppp sh / push / wifi          SSH、rsync、USB 开关 Wi-Fi 上的 SSH
rmppp list / upload / download  USB 网页接口
rmppp mkdir                     通过 SSH 写 xochitl 文件夹对象
rmppp books                     设备与本地目录的 EPUB/PDF 两栏对比
```

`rmppp-cn` 的主机发现和文件传输都交给 `rmppp sh` / `rmppp push`。`rmppp` 的
局域网发现可选地复用同级的 [`lan-scan`](../lan-scan)；
`host/rmppp/etc/lan-scan-rmppp.conf` 让裸 `lan-scan` 也能认出平板（纯数据，
不含代码）。

## 仓库结构

`host/` 是“在你电脑上运行、为平板服务”的全部内容。平板上没有需要编译或安装的
代码——平板只通过 USB SSH 和 HTTP 被访问——所以一个 `host/` 分组就够了。
`docs/` 放长文指南。

```
rmppp/
  host/rmppp/        Rust crate：rmppp（src/、tests/、etc/lan-scan-rmppp.conf）
  host/rmppp-cn/     启动器 rmppp-cn、rmppp_cn/ 包、fonts.conf.in、tools/fcprobe*
  docs/rmppp-cn.md   rmppp-cn 指南
  Makefile          check / install / links / cn
```

## 文档与文件夹：为什么用两条通道

平板的 xochitl 对象库是扁平的。文档和文件夹是同一类对象：
`<uuid>.metadata` 里 `type` 为 `DocumentType` 或 `CollectionType`，再有
`.content`/`.local`；层级靠 `parent` GUID 表示，磁盘上并没有真正的嵌套目录。

USB 网页接口只暴露了对象库的一部分能力：

| 操作 | 对象 | HTTP 端点 | 命令 |
| --- | --- | --- | --- |
| 列根目录/文件夹 | 两者 | `GET /documents/…` | `rmppp list` |
| 上传文档 | `DocumentType` | `POST /upload` | `rmppp upload` |
| 下载 PDF/rmdoc | `DocumentType` | `GET /download/…` | `rmppp download` |
| 创建文件夹 | `CollectionType` | **无** | `rmppp mkdir`（SSH 脚本） |
| 移动/改名/删除 | 两者 | **无** | — |

网页接口没有 `mkdir`，而 `POST /upload` 只能把文档导入到**已存在的**
collection（按“最后列出的文件夹”规则）。这个不对称决定了 `rmppp` 内部的分工：

- **文件**走 HTTP 上传：由设备自己的导入器生成 `.content`、page ID、缩略图
  和 EPUB 转换。用 SSH 自己重写这套东西会强依赖固件版本，风险很高。
- **文件夹**没有 HTTP 端点。它的对象很小——`type: CollectionType`、一个
  `parent`、空的 `.content`/`.local`——所以 `rmppp mkdir` 通过 SSH 直接写，
  重启一次 xochitl 让它重新索引，然后 `rmppp upload` 就能上传到新文件夹。
  上传时缺失的目录会自动创建。
- 只有这种绕过 xochitl 的写入才需要停/启；网页上传由 xochitl 自己处理，
  不需要重启。

所以目录树本质上是 `parent` 关系图，不是真实的嵌套文件系统。如果未来固件
增加了创建文件夹的端点，这一小段 SSH 就可以去掉。

## 常用命令

```sh
rmppp list                          # 根目录，只列一层；显示 ID、TYPE、MODIFIED、NAME
rmppp list _books_epub              # 设备路径（大小写敏感），只列一层
rmppp list <guid>
rmppp list --recursive              # 递归进入文件夹
rmppp list --sort name              # 同级按名称排序（默认按修改时间）
rmppp list --recursive --json       # 带 Path 的平铺树（给脚本 / books 用）

rmppp upload book.pdf               # 上传到设备根目录
rmppp upload book.pdf _books_epub   # 上传到已存在的文件夹
rmppp upload ./library _books_epub  # 递归上传；缺失目录自动创建

rmppp download _books_epub/七杀简史           # 写成 七杀简史.pdf
rmppp download _books_epub _downloads        # 递归导出
rmppp download <guid> --format rmdoc

rmppp mkdir _books_epub/2026       # 自动创建整条路径
rmppp books ~/Books                 # 设备与本地目录对比
rmppp sh 'uname -a'
rmppp push ./app /home/root/app/ --delete
rmppp wifi --on
```

设备路径大小写敏感，用 `/` 分隔。形如 UUID 的参数按设备 ID 处理；名字唯一时
也可以只写名字。

## 安装

需要 Rust、OpenSSH、Python 3（仅标准库）、`rsync`、`curl`；平板需要开启 SSH
（给 `rmppp sh`/`rmppp mkdir`/`rmppp-cn`）和“设置 → 存储 → USB 网页接口”
（给 `rmppp list`/`upload`/`download`）。

```sh
git clone git@github.com:qqiwei/rmppp.git
cd rmppp

# 唯一的 rmppp 可执行文件（sh、push、wifi、list、upload、download、mkdir）
cargo install --path host/rmppp

# 把 rmppp-cn 启动器链接进 PATH（默认：/opt/homebrew/bin）
make links

# 中文支持
rmppp-cn install
```

`make install` 会执行 `cargo install --path host/rmppp`，Cargo 默认把可执行文件
装到 `~/.cargo/bin`；确认这个目录在 `PATH` 上。Linux 或没有 Homebrew 时，
可以自己指定链接目录：`make links BIN=~/.local/bin`。

旧的 `rmpp`、`rmpp-sh`、`rmpp-web` 二进制、它们的软链接，以及 `RMPP_*` /
`SSH_RM_*` 环境变量都不再使用；用上面的命令重装一次，再跑 `make links` 清理
旧链接。

`rmppp-cn` 需要时会自动找平板：运行 `rmppp sh --scan`，优先使用 USB
（`10.11.99.1`）。也可以用 `-H 192.0.2.2` 跳过发现，或者在 `rmppp` 不在 `PATH`
上时用 `--rmppp /path/to/rmppp` 指定。

## 开发

```sh
make check                      # Rust fmt + clippy -D warnings + 测试，再跑 Python

python3 -m py_compile host/rmppp-cn/rmppp_cn/*.py
host/rmppp-cn/rmppp-cn --help
```

`host/rmppp/tests/` 有两套端到端测试：`sh_cli.rs` 覆盖 SSH 动词，
`web_cli.rs` 会起一个本地 mock USB 网页接口。CI 在每次 push 时执行
`make rust` 和 `make python`。

## 许可证

MIT，见 [LICENSE](LICENSE)。
