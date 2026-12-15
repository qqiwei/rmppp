# rmppp — one command for the reMarkable Paper Pro

`rmppp` combines the two transports the tablet exposes into one binary:

- **SSH/rsync** for a shell, file pushes, and the USB Wi-Fi switch.
- **USB web interface** for listing, uploading PDF/EPUB and exporting PDF/rmdoc.
- **xochitl folder objects** for creating device folders, because the web
  interface has no `mkdir` endpoint.
- **A comparison TUI** (`rmppp books`) that pairs the device library with a
  local folder, downloads/uploads files and suggests directions by size.

The tablet is reached at its fixed USB address `10.11.99.1`; no service runs on
the tablet, and nothing is installed there.

## Install

Requires Rust, OpenSSH, `rsync` and `curl`.

```sh
cargo install --path host/rmppp
# or
cargo install --git git@github.com:qqiwei/rmppp.git rmppp
```

Cargo installs the binary into its bin directory (`~/.cargo/bin` by default).
The old `rmpp` / `rmpp-sh` / `rmpp-web` binaries and the `RMPP_*` variables are
gone; remove their symlinks and reinstall `rmppp` once.

## Commands

### SSH and rsync

```sh
rmppp sh                              # interactive ssh session
rmppp sh 'uname -a'                   # one remote command
rmppp sh --host 192.0.2.2 'id'
rmppp sh --scan                       # probe for tablets and print them
rmppp sh --scan=all --through=wifi    # every dropbear host on the LAN

rmppp push ./app /home/root/app/      # rsync a file or directory
rmppp push ./app /home/root/app/ --delete --dry-run

rmppp wifi --on                       # enable SSH over Wi-Fi through USB
rmppp wifi --off
```

`--through=usb|wifi|auto` selects the transport (default `auto`: USB first,
then the last known Wi-Fi address, then a LAN scan). `--host` skips probing.
`--through` and `--host` are alternatives.

### Web interface

```sh
rmppp list                            # root, one level; ID, TYPE, MODIFIED, NAME
rmppp list _books_epub                # a device path, one level
rmppp list <guid>
rmppp list --recursive                # descend into collections
rmppp list --sort name                # sort siblings (default: modified, newest first)
rmppp list --recursive --json         # flat tree with a synthetic Path

rmppp upload book.pdf                 # root
rmppp upload book.pdf _books_epub     # an existing folder
rmppp upload ./library _books_epub    # recursive; missing folders are created

rmppp download _books_epub/七杀简史            # -> 七杀简史.pdf
rmppp download _books_epub _downloads        # recursive export
rmppp download <guid> --format rmdoc          # raw notebook archive
```

The human `list` output shows the device's `ModifiedClient` timestamp in local
time. Siblings are sorted by `--sort modified` (newest first), `name`, `type`,
or `id`; `--json` keeps the device payload (plus `Path` with `--recursive`) for
scripts, sorted the same way.

### Folders

```sh
rmppp mkdir _books_epub/2026           # creates parents too
rmppp mkdir _books_epub/2026 --dry-run
```

A folder in the xochitl store is `<uuid>.metadata` with `type:
CollectionType`, a `parent`, an empty `.content` and a `.local` file. The web
interface has no endpoint for that, so `rmppp mkdir` writes it over SSH and
restarts xochitl once so the folder appears in listings. `rmppp upload` calls
this automatically when its target does not exist.

### Comparing a library

```sh
rmppp books ~/Books                      # device root vs a local folder
RMPPP_BOOKS_ROOT=~/Books rmppp books     # the same through the environment
rmppp books ~/Books --device _books_epub # limit the device side to a folder
rmppp books ~/Books --indent 2 --cache-ttl 60
```

`books` opens an aligned two-pane view: the device on the left, the local
folder on the right. Only PDF/EPUB documents take part; a local `X.epub` is
paired with the device's converted `X.pdf`, so both share one row. Folders are
navigation only and are never compared.

| Key | Action |
| --- | --- |
| `←` / `→` | switch the active pane |
| `↑` / `↓` | move through parents, siblings and children |
| `enter` | fold/unfold a folder (children load on first expand) |
| `ctrl+←` | copy the selected file local → device |
| `ctrl+→` | copy the selected file device → local |
| `ctrl+d` twice | delete the selected file on the active side (3 s to confirm) |
| `r` | clear the folder cache and reload |
| `q` / `esc` | quit |

A yellow arrow between the panes suggests a direction for PDFs whose sizes
differ: the larger file is treated as the source, so the arrow points at the
side that would receive it. After an actual copy the arrow turns green and
keeps the real direction. Device sizes and ink counts are read over SSH from
the `<uuid>.pdf` and `<uuid>/*.rm` files xochitl already stores, one batch per
expanded folder; the web export endpoint is never asked for headers because on
this firmware a HEAD/range request stalls its single worker.

### Annotated documents

A document with `.rm` ink shows a `✎` marker on the device side. Its
comparison uses the rmdoc payload (PDF plus ink) against the local
`X.rmdoc`, not the PDF sizes; an unannotated document keeps the plain PDF
comparison. `ctrl+→` on an annotated document saves three files:

- `X.rmdoc` — the complete bundle (PDF plus every ink layer);
- `X.pdf` — the original PDF extracted from the bundle;
- `X.annotated.pdf` — rendered automatically by rmppp's built-in Rust port of
  rmdocs (MIT): V6 page parsing, the same pen/brush model and page merge as
  rmdocs 3.5.3, producing the same pages, sizes and strokes without Python,
  uv or cairo. If the built-in renderer cannot read the archive, external
  converters are tried in order: `rmdocs` (directly or through `uv run --with
  rmdocs`), `remarquee`, `rmconvert`/`rmconvert.sh`. It is a sidecar and never
  becomes a comparison row of its own.

rmdoc is device input only: `ctrl+←` refuses to upload a bundle, because the
web interface accepts PDF/EPUB. No extra converter is required for the
annotated PDF; install `rmdocs`, `remarquee` or `rmconvert.sh` only if you
want a fallback.

Listings are lazy: only an expanded folder is fetched, and it stays reusable
for `--cache-ttl` seconds (default 30; `0` disables reuse). Collapsed folders
are not compared. Device deletes run `rm` in the xochitl store over SSH and
restart xochitl; local deletes remove the file directly.

## Device paths and GUIDs

- Paths are **case-sensitive** and separated by `/` (`Books` and `books` are
  different folders).
- A UUID-shaped argument is treated as a device ID; anything else is a path.
  A bare name is accepted when it is unambiguous; otherwise use the full path
  or the GUID.
- A device folder is downloaded recursively into the local target, preserving
  relative paths. The default local target is the current directory.

## Passwords and environment

The tablet's SSH password is under Settings → Help → Copyrights and licenses.

```text
RMPPP_PASS          password for the askpass helper
RMPPP_PASS_FILE     password file (default ~/.config/rmppp/ssh.pass)
RMPPP_TRUST_LAN     1 = trust LAN-scanned hosts without asking
RMPPP_LAN_SCAN      override the lan-scan binary (default: lan-scan on PATH)
RMPPP_BOOKS_ROOT    default local root for `rmppp books`
```

The password is passed to `ssh` through an askpass helper, never in argv. The
Wi-Fi address and the askpass helper live in `~/.cache/rmppp`.

## Web interface limits

| Operation | Endpoint |
| --- | --- |
| list root / folder | `GET /documents/`, `GET /documents/{guid}` |
| upload PDF/EPUB | `POST /upload` |
| export PDF | `GET /download/{guid}/pdf` |
| raw notebook archive | `GET /download/{guid}/rmdoc` (firmware ≥ 3.9) |
| create/rename/move/delete | **no endpoint** |

- Uploads land in the last folder that was listed; `rmppp upload` handles that.
- EPUB conversion happens on the device. `rmppp upload` polls for the new
  document for up to 60 seconds.
- PDF download is an export: annotations are flattened into the page, not
  editable PDF annotation objects. `--format rmdoc` instead returns the raw
  notebook archive: the original PDF, the per-page `.rm` stroke files and
  metadata. It is not a PDF you can open directly; it is the lossless copy for
  backup, re-import to the tablet, or conversion with tools such as `rmc`.
- The interface is unauthenticated and meant for the USB cable.

## Development

```sh
make check
cargo test -p rmppp
```

`tests/sh_cli.rs` covers the SSH verbs; `tests/web_cli.rs` starts a mock USB web
interface and exercises uploads, downloads, path resolution and `mkdir`.

## License

MIT — see [LICENSE](../../LICENSE). Not affiliated with reMarkable.
