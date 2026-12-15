# rmppp-cn — reMarkable Paper Pro 中文支持

Paper Pro 的原厂固件在界面里渲染中文时会出现方块（□□□）——文档名、文件夹名、
PDF 目录面板，以及其他由系统绘制文本的位置——尽管设备自带中文字体，PDF
**内容**里的中文也完全正常。`rmppp-cn` 用一条命令修好界面这一侧：

```console
$ rmppp-cn install
```

（`make links` 会把启动器链接进 PATH；也可以直接运行 `host/rmppp-cn/rmppp-cn`。）

它做三件事：按平板**实际安装的字体**，把仓库里的
[`fonts.conf.in`](../host/rmppp-cn/fonts.conf.in) 渲染成本地
`host/rmppp-cn/.build/fonts.conf`（已 gitignore），
用 `rmppp push` 推到平板，再重启一次界面。
不做绑定挂载（bind mount）、不修改系统分区。

## 它解决的问题

- **现象**：书架、文件夹、PDF 目录里的中文是方块，PDF 正文的中文正常。
- **原因**：界面把名字交给 fontconfig 选字体，默认匹配到的是没有汉字字形的
  `Noto Sans`，而不是已安装的 `Noto Sans SC`。
- **修复**：在用户级 fontconfig 配置目录放一份规则文件，让中文请求优先使用
  `Noto Sans SC`。文件在 `/home/root` 下，重启和固件升级后依然有效。

## 依赖：rmppp

地址发现、SSH 和文件推送都交给
[rmppp](https://github.com/qqiwei/rmppp)，`rmppp-cn` 不再自己实现一套：

- 它先试 USB（`10.11.99.1`），再试记住的 Wi-Fi 地址，最后扫描本地网段；
- 密码由它处理（`RMPPP_PASS` 或 `~/.config/rmppp/ssh.pass`），不进入命令行；
- `rmppp push` 用 rsync 通过同一条链路推文件；
- `rmppp sh '命令'` 直接在平板上执行命令。

安装：

```sh
git clone git@github.com:qqiwei/rmppp.git
cd rmppp
cargo install --path host/rmppp
make links          # 把 rmppp-cn 链接进 PATH（BIN 可覆盖）
```

`rmppp-cn` 需要 Python 3（仅标准库）、PATH 上的 `rmppp`，以及 `push` 用的
`rsync`。如果 `rmppp` 不在 PATH 上，可以用 `--rmppp /path/to/rmppp`
指定。

不指定地址时，`rmppp-cn` 会运行 `rmppp sh --scan`（只读，只读 banner，不认证）拿
到平板地址，优先用 USB 地址；也可以用 `-H 192.0.2.2` 直接指定（`RMPPP_HOST`
环境变量会由 `rmppp-cn` 转成 `--host`）。

## 背景：fontconfig 在 Linux 里做什么

fontconfig 是 Linux 上的**字体匹配库**。它不是常驻服务，而是每个用到字体的
程序（Qt、GTK、浏览器、终端……）在启动时加载的共享库，负责三件事：

1. **发现字体**：扫描字体目录（`/usr/share/fonts`、`~/.local/share/fonts`、
   `~/.fonts` 等），为每个字体建立属性索引（族名、样式、支持的语言、字符集）；
2. **读取规则**：读 XML 配置，决定"某个请求应该优先落到哪个字体族"；
3. **解析请求**：把一个"字体请求"（pattern）变成**一个具体的字体文件**。

### 配置分两层

| 层级 | 路径 | 说明 |
|---|---|---|
| 系统 | `/etc/fonts/fonts.conf`（内部 `include conf.d/*.conf`） | 发行版/固件提供 |
| 用户 | `$HOME/.config/fontconfig/fonts.conf` | 每个用户自己的补充规则 |

两层是**合并**关系：用户配置不是替换系统配置，而是在系统配置的基础上追加规则。
`xochitl` 以 root 运行、`HOME=/home/root`，所以它读的用户配置就是
`/home/root/.config/fontconfig/fonts.conf`。

### 请求长什么样

fontconfig 的请求（pattern）是"冒号分隔的属性列表"，第一段默认是字体族：

```
sans-serif:lang=zh:weight=200
    ↑         ↑        ↑
  字体族    语言      字重
```

fontconfig 会给每个已装字体打分：**family 匹配的权重很高**，`lang`（语言）和
字符集覆盖情况参与打分。最后返回分数最高的那个——注意，这是"最匹配"，
**不保证这个字体真的有你要画的每一个字**。

### 缓存与工具

解析结果会缓存（`/var/cache/fontconfig`、`~/.cache/fontconfig`），字体变化后可用
`fc-cache -f` 重建。常用工具：

| 命令 | 作用 |
|---|---|
| `fc-match [pattern]` | 只输出最匹配的一个字体 |
| `fc-match -s [pattern]` | 输出排序后的候选列表（第一行仍是最优） |
| `fc-match -a [pattern]` | 输出未裁剪的完整排序列表 |
| `fc-match -v [pattern]` | 详细模式，显示匹配到的完整 pattern 和属性 |
| `fc-match -f '%{family[0]}\n' [pattern]` | 自定义输出格式，只打印族名 |
| `fc-list :lang=zh` | 列出所有声明支持中文的字体 |

## 设备是怎么"知道要显示中文"的

reMarkable 是一台 Linux 设备（Yocto 构建），界面是 Qt 应用 `xochitl`。它**不会**
先"检测这段文字是不是中文"再换字体，流程大致是：

1. 界面把一段文字（比如 `.metadata` 里的 `visibleName`）交给 Qt 的文本引擎；
2. Qt 按控件当前设置的字体族（这里通常是 `Noto Sans` 这类 UI 字体）向
   fontconfig 要字体文件；
3. 如果字体缺字，Qt 可能继续通过 fontconfig 找后备字体（是否回退、怎么回退
   由 Qt 和控件决定；本次实测里没有观察到按字符集的请求，见下文）；
4. fontconfig 返回谁，界面就用谁画；没有字形的字符就画成方块。

`fc-match` 就是第 2、3 步所用同一套查询（`FcFontMatch` / `FcFontSort`）的命令行
入口，所以它能**精确复现**界面会选到哪个字体。

### 实测：界面到底发了什么请求

`fc-match` 只是命令行等价物。为了看 `xochitl` 真正发出的 pattern，可以用一个
`LD_PRELOAD` 小探针拦截 `FcFontMatch` / `FcFontSort`，把 family、lang、charset
写进日志。探针源码在 [`host/rmppp-cn/tools/fcprobe.c`](../host/rmppp-cn/tools/fcprobe.c)
（仅用于复现这次测量，
`rmppp-cn` 运行时不会用到它）。

在一台书架上有中文书名的设备上（3.29.1.0）抓到 22 次调用（18 次 match、
4 次 sort）。最关键的一条：

```text
[sort] reMarkable Sans,Noto Sans,DejaVu Sans,Verdana,Arial,…,
       PingFang SC,…,sans-serif | lang=en | charset=-1
```

`[match]` 调用则是这个形状：

```text
[match] Noto Sans | lang= | charset=-1
[match] Noto Sans Mono | lang= | charset=-1
```

统计结果：

| 观测项 | 结果 |
|---|---|
| 带 `lang=zh` 的请求 | **0 次** |
| 带字符集（`charset>=0`）的请求 | **0 次** |
| 主界面字体列表首项 | `reMarkable Sans` |
| 列表里的中文字体 | **没有** `Noto Sans SC`；只有未安装的 Microsoft YaHei、PingFang SC 等占位族 |

于是默认行为是：

1. 界面**不告诉** fontconfig "这是中文"（无 `lang=zh`、无字符集）；
2. 它给出一个以 `reMarkable Sans` 开头的候选族列表，展开后包含 `Noto Sans`，
   却不包含设备上真正有汉字的 `Noto Sans SC`；
3. fontconfig 按族名顺序返回 `Noto Sans`（无汉字字形）；
4. 抓到的调用里没有按字符集的后备查询，界面直接用这个字体画 → 方块。

这解释了为什么修复必须改**族列表顺序**：`lang=zh` 规则对这套 UI 根本不会触发。
模板里保留语言规则是给其他会标记语言的应用兜底，但修好书架的是 family 规则
（`reMarkable Sans` / `Noto Sans` / 通用族）。

`fc-match` 仍可用于快速验证：

```console
$ fc-match "sans-serif:lang=zh"    # 修复前 Noto Sans，修复后 Noto Sans SC
```

注意它只回答"排序第一是谁"，不验证字形覆盖。

### 自动化测量脚本

`host/rmppp-cn/tools/fcprobe.sh` 把上面整个过程自动化：编译探针 → 临时停用 rmppp-cn 的规则
（否则日志里的 pattern 已经包含规则注入的中文字体）→ 放一个中文测试条目 →
重启 `xochitl` 抓取请求 → 统计 → 恢复现场（包括 Ctrl-C 退出）。

```sh
host/rmppp-cn/tools/fcprobe.sh                          # 自动发现设备
host/rmppp-cn/tools/fcprobe.sh --host 192.0.2.2
host/rmppp-cn/tools/fcprobe.sh --so /path/to/fcprobe.so # 复用已编译的探针
```

输出示例（3.29.1.0）：

```text
calls       match=9 sort=3 total=12
lang=zh     0
charset>=0  0
first sort  reMarkable Sans,Noto Sans,DejaVu Sans,Verdana
cjk fonts   Noto Sans SC
cjk in list no
```

原始日志默认保存在 `.build/fcprobe.log`（已 gitignore）。退出时会恢复
`fonts.conf`、删除临时 drop-in 和测试条目；`--keep-demo` / `--keep-probe`
可以保留现场。

编译需要 `aarch64-linux-gnu-gcc`，或者本机 Lima VM（`PMPPP_VM`，默认
`rmppp-build`）；也可以用 `--so` 直接给一个编好的探针。

## 名字存在哪里：为什么 PDF 正常、名字不正常

书架显示的名字**不是 PDF 的文件名**。整座文档库是加密 `/home` 分区里的一个
扁平对象存储：

```
/home/root/.local/share/remarkable/xochitl/
    <uuid>.pdf         原始 PDF
    <uuid>.metadata    {"type":"DocumentType","visibleName":"…","parent":"…"}
    <uuid>.content     页面列表、缩放/工具状态
    <uuid>.pagedata    每页一行（模板/背景）
    <uuid>.local       {"contentFormatVersion": 2}
    <uuid>.thumbnails/ 书架缩略图（生成）
    <uuid>.highlights/ 标注
    <uuid>.textconversion/
```

文件夹也是对象，`"type": "CollectionType"`；文档通过 `parent` 指向所属文件夹。
改名只重写 `visibleName`，所以同步、书签、标注都不会失效。

USB 网页上传（`10.11.99.1` 的 `POST /upload`，由 `xochitl` 内置、
`libQtWebAppHttpServer` 提供）生成的也是这套结构：新的 UUID、
`<uuid>.pdf` 里是原始字节、原文件名存进 `visibleName`。

所以方块是**纯粹的渲染问题**：`visibleName` 是合法的 UTF-8，只是选中来画它的
字体没有汉字字形。PDF 正文之所以正常，是因为它用的是文档内嵌字体，和 UI 字体
栈无关。

## PDF 目录面板为什么也算在内

PDF 阅读器的目录（Contents）面板画的是文档 `/Outlines` 树里的书签标题。CJK
书签在 PDF 里必须是带 BOM 的 UTF-16BE 文本字符串，例如
`/Title <FEFF7B2C4E007AE0…>`；渲染时用的仍然是同一套 UI 字体，所以字体规则修好
后目录面板也跟着正常。

`rmppp-cn demo add` 生成的测试 PDF 就带这样的中文书签（第一章 绪论 /
第二章 方法与实现 / 第三章 结论与展望），一次就能验证名称和目录面板。

如果某个 PDF 的书签是旧编码（不是 UTF-16）写的，它仍会显示乱码——那是文档
生成工具的问题，改字体规则没用。

## 它改了什么

配置是一个**模板 + 本地生成**的流程，仓库里不保存最终文件：

```
host/rmppp-cn/fonts.conf.in                 仓库里的模板（含占位符）
      │  install 时按设备字体渲染
      ▼
host/rmppp-cn/.build/fonts.conf             本地生成，.gitignore
      │  rmppp push
      ▼
/home/root/.config/fontconfig/fonts.conf     平板上的用户级配置
```

模板里有两个占位符，渲染时替换成设备上的真实族名：

| 占位符 | 来源 | 本机示例 |
|---|---|---|
| `@CJK_FAMILY@` | `fc-list :lang=zh family`（优先含 `SC`/`CJK`/`Han` 的） | `Noto Sans SC` |
| `@UI_FAMILY@` | `fc-match -f '%{family[0]}' sans-serif`（界面默认族） | `Noto Sans` |

**为什么不把最终文件写死在仓库里**：不同固件/设备的中文字体族名不一样
（`Noto Sans SC`、`Noto Sans CJK SC`、`Source Han Sans`……），界面默认族也可能
变。写死一份只在当前设备上有效；生成则拿到哪台设备就适配哪台。生成结果是本地
文件，不提交、不污染仓库。

系统文件 `/etc/fonts/fonts.conf` **没有改**（系统只读；`/etc` 本身还是内存
overlay，重启还原）。两个文件同名但路径不同，fontconfig 会把用户配置与系统配置
**合并**。

推送方式就是：

```sh
rmppp push host/rmppp-cn/.build/fonts.conf /home/root/.config/fontconfig/
```

如果平板上已经有一份**不是** `rmppp-cn` 生成的 `fonts.conf`，安装前会自动备份成
`fonts.conf.bak-<时间戳>`；如果设备上的内容和本地生成的一致，则跳过推送。

持久性：

| 位置 | 重启后 | 固件升级后 |
|---|---|---|
| `/home/root/.config/fontconfig/fonts.conf` | 保留 | 保留（`/home` 不被升级覆盖） |
| `/home/root/.local/share/fonts/*.ttf`（可选字体） | 保留 | 保留 |
| `/etc/fonts/…`、`/etc/systemd/…`（drop-in） | 丢失（内存 overlay） | 丢失 |

恢复出厂设置会清空 `/home`，重跑一次 `install` 即可。

`install` 写完配置会在设备上跑 `fc-match` 自检：如果返回的字体不在规则期望的
族里，直接报错，而不是留下一个"看起来装好了"的状态。

## 核心规则与代码位置

### 规则

规则模板就是仓库里的 [`host/rmppp-cn/fonts.conf.in`](../host/rmppp-cn/fonts.conf.in)，渲染后的
`.build/fonts.conf` 里 `@CJK_FAMILY@` / `@UI_FAMILY@` 已经换成真实族名。核心是
这几条：

```xml
<fontconfig>
  <!-- 1. 会标记语言的应用：任何带 zh 的请求优先中文字体。
         实测中 xochitl 并不发送 lang=zh，这条是给其它应用的保险。 -->
  <match target="pattern">
    <test name="lang" compare="contains"><string>zh</string></test>
    <edit name="family" mode="prepend" binding="strong">
      <string>Noto Sans SC</string>
    </edit>
  </match>

  <!-- 2. 界面自己的字体族（实测请求以它开头） -->
  <match target="pattern">
    <test name="family"><string>reMarkable Sans</string></test>
    <edit name="family" mode="prepend" binding="strong">
      <string>Noto Sans SC</string>
    </edit>
  </match>

  <!-- 3. 界面还会请求系统默认族（本机为 Noto Sans） -->
  <match target="pattern">
    <test name="family"><string>Noto Sans</string></test>
    <edit name="family" mode="prepend" binding="strong">
      <string>Noto Sans SC</string>
    </edit>
  </match>

  <!-- 4. sans-serif / serif 等通用族同理 -->
</fontconfig>
```

这是 fontconfig 的**声明式规则**：`<test>` 是条件，`<edit mode="prepend">` 表示
"把 `Noto Sans SC` 插到 family 列表最前面"，`binding="strong"` 表示强绑定、参与
最终排序。`fc-match -s` 的第一名因此从 `Noto Sans` 变成 `Noto Sans SC`。

### 代码结构

表中路径相对 `host/rmppp-cn/`（`rmppp` 除外）：

| 文件 | 职责 |
|---|---|
| `rmppp-cn` | 启动器：把 `host/rmppp-cn/` 加入 `sys.path`，调用 `rmppp_cn.cli` |
| `rmppp_cn/cli.py` | 参数解析与各命令（install / status / uninstall / fonts / demo） |
| `rmppp_cn/transport.py` | **唯一**和 `rmppp` 打交道的地方：`rmppp sh --scan`、`--host`、`rmppp sh`、`rmppp push` |
| `rmppp_cn/device.py` | 设备探针、`fc-match`、重启 `xochitl`、上传字体 |
| `rmppp_cn/config.py` | 读取模板、挑字体族、渲染、写 `.build/fonts.conf` |
| `rmppp_cn/demo.py` | 生成测试 PDF、添加/删除测试条目 |
| `rmppp_cn/common.py` / `ui.py` | 常量、错误类型、终端输出 |
| `host/rmppp/` | Rust 工具 `rmppp`：主机发现、SSH、rsync 推送 |

`transport.py` 是唯一需要理解 `rmppp` 的地方：主机发现（`rmppp sh --scan`）、
远端命令（`rmppp sh`）、文件推送（`rmppp push`）、地址固定（`--host`）。其它模块只调用
`Transport.sh()` / `.push()` / `.read()`，不再拼 ssh 参数。

真正的"排序翻转"由 fontconfig 在运行时执行，不是工具去改任何进程的内存。

## 使用方法

```console
$ rmppp-cn install                 # 自动发现设备、推送配置、重启界面
$ rmppp-cn status                  # 查看字体匹配结果
$ rmppp-cn demo add                # 在书架上放一个中文测试条目
$ rmppp-cn demo remove
$ rmppp-cn uninstall               # 删除配置和测试条目
```

地址默认由 `rmppp sh --scan` 自动发现；也可以：

```console
$ rmppp-cn install -H 192.0.2.2
$ RMPPP_HOST=192.0.2.2 rmppp-cn status
```

密码沿用 `rmppp` 的机制（`RMPPP_PASS` 或 `~/.config/rmppp/ssh.pass`）；
`-p '密码'` 只是把它转成 `RMPPP_PASS` 传给子进程，方便临时使用。

常用参数：`--no-restart`（不重启界面，避免打断当前文档）、`--dry-run`
（只打印将要做的改动）、`--font 路径`（设备上没有中文字体时上传一份）、
`--rmppp 路径`（`rmppp` 不在 PATH 上时）。

安装后执行 `demo add`，书架上会出现文件夹 **中文文件夹**，里面是文档
**中文测试书名**。它是一个生成的三页 PDF，目录项是中文（**第一章 绪论** 等），
所以看一眼就能同时验证名称和目录面板：

```console
$ rmppp-cn install --demo
```

用 `rmppp-cn demo remove` 删除测试条目（`uninstall` 也会一并删除）。测试条目的
UUID 记录在 `/home/root/.config/rmppp-cn/demo`，所以删除时只会删自己创建的内容。

## 验证

```sh
rmppp sh 'fc-match "sans-serif:lang=zh"'    # 应为 Noto Sans SC，而不是 Noto Sans
rmppp sh 'fc-match "Noto Sans"'             # 应为 Noto Sans SC
rmppp sh 'fc-match -s "sans-serif:lang=zh"' # 排序列表里 SC 应在第一行
rmppp sh 'fc-match "reMarkable Sans"'       # 界面自己的族，应为 Noto Sans SC
```

或者在电脑上：

```console
$ rmppp-cn status
tablet      10.11.99.1（来自 rmppp sh --scan）
xochitl     active
home        /home/root
sans-serif  Noto Sans
cjk fonts   Noto Sans SC
config      /home/root/.config/fontconfig/fonts.conf（rmppp-cn 管理）
  fc-match sans-serif:lang=zh           -> Noto Sans SC
  fc-match serif:lang=zh                -> Noto Sans SC
  fc-match Noto Sans                    -> Noto Sans SC
demo        none
```

## 安全性

- 只接受 root 登录，且要求设备上存在 `/usr/bin/xochitl`，不会误操作别的机器；
- 不写 `/usr`，持久改动只有 `/home/root` 下的配置（和可选的字体）；
- 已有非 `rmppp-cn` 的 `fonts.conf` 会先备份；
- `uninstall` 只删除带 `rmppp-cn` 标记的文件，以及 `~/.config/rmppp-cn/demo` 里
  记录的测试条目；
- 重启界面用 `systemctl reset-failed xochitl` + `systemctl restart xochitl`，
  然后等待单元回到 active 并报告结果。

## 常见问题

- **找不到设备** —— `rmppp sh --scan` 没结果时，先按一下平板电源键（设备会休眠、
  关 Wi-Fi），或者用 `-H` / `RMPPP_HOST` 指定地址。
- **安装后仍是方块** —— 先看 `rmppp-cn status`。如果 `fc-match` 那几行显示
  `Noto Sans`，说明配置文件没有被读取（或者界面没有重启）。可以再执行一次
  `rmppp-cn install`。
- **`fc-match` 已经显示 SC，界面还是方块** —— 界面没有重启，仍在使用启动时读到
  的旧配置；执行 `rmppp sh 'systemctl restart xochitl'` 或重跑安装。
- **不是方块而是乱码** —— 这是文档元数据的编码问题，不是字体问题。
  `visibleName` 必须是 UTF-8。
- **PDF 目录面板是乱码** —— 书签标题是旧编码；需要重新生成文件。
- **某个应用里的中文仍不正常** —— 那个应用可能自带字体或使用了
  `NoFontMerging`。`rmppp-cn` 针对的是原厂界面（xochitl）。
- **自检报错"没有读取用户级配置"** —— 这台设备的 fontconfig 不走用户配置，
  当前版本不做自动兜底；请把 `status` 输出提 issue。
- **恢复出厂设置后失效** —— `/home` 被清空，重跑一次 `rmppp-cn install`。

## 开发

代码分成一个小包：`host/rmppp-cn/rmppp-cn` 只是启动器，逻辑在 `rmppp_cn/` 下
（`cli` / `transport` / `device` / `config` / `demo`）。没有构建步骤，也不依赖
测试框架：

```console
$ python3 -m py_compile host/rmppp-cn/rmppp-cn host/rmppp-cn/rmppp_cn/*.py
$ rmppp-cn status -H <tablet>
$ rmppp-cn install --dry-run -H <tablet>
```

改传输行为只需要动 `rmppp_cn/transport.py`；改规则只需要动 `fonts.conf.in`，
重跑 `install` 即可，Python 代码不需要动（渲染、自检都从模板/结果里读取）。
`.build/` 和 `__pycache__/` 已在 `.gitignore` 里。

## 许可证

MIT。与 reMarkable 官方无关。
