# rmppp

**English** | [简体中文](README.zh-CN.md)

Tools for the reMarkable Paper Pro, kept in one repository:

| Tool | Kind | What it does |
| --- | --- | --- |
| [`rmppp`](host/rmppp/README.md) | Rust binary | One command for SSH/rsync, the USB web interface, device folders, and a PDF/EPUB comparison TUI |
| [`rmppp-cn`](docs/rmppp-cn.md) | Python CLI | Chinese font support: renders a fontconfig rule from the tablet's installed fonts, pushes it, restarts the UI |

`rmppp` has four groups of verbs:

```sh
rmppp sh / push / wifi          SSH, rsync, SSH-over-Wi-Fi switch
rmppp list / upload / download  USB web interface
rmppp mkdir                     xochitl folder objects over SSH
rmppp books                     two-pane EPUB/PDF comparison with a local folder
```

`rmppp-cn` uses `rmppp sh`/`rmppp push` for discovery and transfers. `rmppp` also
shares LAN discovery with the sibling [`lan-scan`](../lan-scan) utility;
`host/rmppp/etc/lan-scan-rmppp.conf` teaches a plain `lan-scan` to name the
tablet (data only, no code).

## Layout

`host/` is everything that runs on your computer and serves the tablet. There is
no on-device code — the tablet is reached over USB SSH and HTTP — so a single
`host/` group is enough. `docs/` holds the long-form guide.

```
rmppp/
  host/rmppp/        Rust crate: rmppp (src/, tests/, etc/lan-scan-rmppp.conf)
  host/rmppp-cn/     launcher rmppp-cn, rmppp_cn/ package, fonts.conf.in, tools/fcprobe*
  docs/rmppp-cn.md   rmppp-cn guide (Chinese)
  Makefile          check / install / links / cn
```

## Documents vs folders: why two transports

The tablet's xochitl store is flat. A document and a folder are the same kind
of object: `<uuid>.metadata` with `type: DocumentType` or `CollectionType`,
plus `.content`/`.local`; hierarchy is a `parent` GUID, not a nested directory
on disk.

The USB web interface exposes only part of that object store:

| Operation | Object | HTTP endpoint | Command |
| --- | --- | --- | --- |
| list root/folder | both | `GET /documents/…` | `rmppp list` |
| upload a document | `DocumentType` | `POST /upload` | `rmppp upload` |
| download PDF/rmdoc | `DocumentType` | `GET /download/…` | `rmppp download` |
| create a folder | `CollectionType` | **none** | `rmppp mkdir` (SSH script) |
| move / rename / delete | both | **none** | — |

There is no `mkdir` endpoint, and `POST /upload` can only import a document
into an **existing** collection (it uses the “last listed folder” rule). That
asymmetry explains the split inside `rmppp`:

- **Files** go through the HTTP upload: the device's own importer creates the
  `.content`, page IDs, thumbnails and EPUB conversion. Reimplementing that
  over SSH would be firmware-specific and easy to break.
- **Folders** have no HTTP endpoint. Their object is small — `type:
  CollectionType`, a `parent`, empty `.content`/`.local` — so `rmppp mkdir`
  writes it directly over SSH, restarts xochitl once to reindex, and then
  `rmppp upload` can import files into the new folder. `rmppp upload` creates
  missing folders on the way automatically.
- The stop/start is only needed for that out-of-band write. A web upload is
  handled by xochitl itself, so it needs no restart.

The directory tree is therefore a `parent` graph, not a real nested filesystem.
If a future firmware adds a create-folder endpoint, the SSH step can disappear.

## Commands

```sh
rmppp list                          # root, one level; ID, TYPE, MODIFIED, NAME
rmppp list _books_epub              # a device path (case-sensitive), one level
rmppp list <guid>
rmppp list --recursive              # descend into collections
rmppp list --sort name              # sort siblings by name (default: modified)
rmppp list --recursive --json       # flat tree with Path (for scripts / books)

rmppp upload book.pdf               # to the device root
rmppp upload book.pdf _books_epub   # to an existing folder
rmppp upload ./library _books_epub  # recursive; creates missing folders

rmppp download _books_epub/七杀简史           # -> 七杀简史.pdf
rmppp download _books_epub _downloads        # recursive export
rmppp download <guid> --format rmdoc

rmppp mkdir _books_epub/2026       # creates the whole path
rmppp books ~/Books                 # compare the device with a local folder
rmppp sh 'uname -a'
rmppp push ./app /home/root/app/ --delete
rmppp wifi --on
```

A device path is case-sensitive and separated by `/`. A UUID-shaped argument is
treated as a device ID. A bare name works only when it is unambiguous.

## Install

Requires Rust, OpenSSH, Python 3 (standard library only), `rsync`, `curl`;
the tablet needs SSH for `rmppp sh`/`rmppp mkdir`/`rmppp-cn` and
Settings → Storage → USB web interface for `rmppp list`/`upload`/`download`.

```sh
git clone git@github.com:qqiwei/rmppp.git
cd rmppp

# The one rmppp binary (sh, push, wifi, list, upload, download, mkdir)
cargo install --path host/rmppp

# Put the rmppp-cn launcher on PATH (default: /opt/homebrew/bin)
make links

# Chinese font support
rmppp-cn install
```

`make install` runs `cargo install --path host/rmppp`. Cargo puts the binary in
its bin directory (`~/.cargo/bin` by default); make sure that directory is on
`PATH`. On Linux, or without Homebrew, pass the link directory yourself:
`make links BIN=~/.local/bin`.

The old `rmpp`, `rmpp-sh` and `rmpp-web` binaries, their symlinks, and the
`RMPP_*` / `SSH_RM_*` environment variables are no longer used. Reinstall once
with the command above and run `make links` to remove stale links.

`rmppp-cn` prompts for the tablet address when needed: it runs `rmppp sh --scan`
and prefers USB (`10.11.99.1`). Use `-H 192.0.2.2` to skip discovery, or
`--rmppp /path/to/rmppp` when the binary is not on `PATH`.

## Development

```sh
make check                      # Rust fmt + clippy -D warnings + tests, then Python

python3 -m py_compile host/rmppp-cn/rmppp_cn/*.py
host/rmppp-cn/rmppp-cn --help
```

`host/rmppp/tests/` has end-to-end suites for both transports: `sh_cli.rs`
covers the SSH verbs and `web_cli.rs` starts a mock USB web interface. CI runs
`make rust` and `make python` on every push.

## License

MIT — see [LICENSE](LICENSE).
