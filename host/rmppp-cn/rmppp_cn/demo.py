"""A disposable Chinese test entry (folder + PDF with a Chinese outline)."""

from __future__ import annotations

import time
import uuid

from .common import DEMO_STATE, LIBRARY, RmpppCnError, q
from .device import restart_ui
from .transport import Transport
from .ui import info, ok, warn

DEMO_FOLDER_NAME = "中文文件夹"
DEMO_DOC_NAME = "中文测试书名"


def build_demo_pdf() -> bytes:
    """A 3-page PDF whose outline titles are Chinese (UTF-16BE text strings)."""
    chapters = [
        ("第一章  绪论", 1),
        ("第二章  方法与实现", 2),
        ("第三章  结论与展望", 3),
    ]
    objects: dict[int, bytes] = {}
    page_objs = [4, 6, 8]
    content_objs = [5, 7, 9]
    outline_objs = [12, 13, 14]

    objects[1] = b"<< /Type /Catalog /Pages 2 0 R /Outlines 10 0 R /PageMode /UseOutlines >>"
    kids = b" ".join(f"{n} 0 R".encode() for n in page_objs)
    objects[2] = b"<< /Type /Pages /Count 3 /Kids [" + kids + b"] >>"

    for i, (_, page_no) in enumerate(chapters):
        page_obj, content_obj = page_objs[i], content_objs[i]
        objects[page_obj] = (
            f"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 1404 1872] "
            f"/Resources << /Font << /F1 11 0 R >> >> /Contents {content_obj} 0 R >>"
        ).encode()
        stream = (
            "q 1 1 1 rg 0 0 1404 1872 re f Q "
            "BT /F1 72 Tf 0 g 200 900 Td (Page " + str(page_no) + ") Tj ET "
            "BT /F1 24 Tf 0 g 200 800 Td (rmppp-cn Chinese outline test) Tj ET"
        ).encode()
        objects[content_obj] = (
            b"<< /Length " + str(len(stream)).encode() + b" >>\nstream\n" + stream + b"\nendstream"
        )

    objects[10] = b"<< /Type /Outlines /First 12 0 R /Last 14 0 R /Count 3 >>"
    for i, (title, _) in enumerate(chapters):
        number = outline_objs[i]
        prev = f"{outline_objs[i - 1]} 0 R".encode() if i > 0 else b"null"
        nxt = f"{outline_objs[i + 1]} 0 R".encode() if i + 1 < len(chapters) else b"null"
        title_hex = "<FEFF" + title.encode("utf-16-be").hex().upper() + ">"
        objects[number] = (
            b"<< /Title " + title_hex.encode()
            + b" /Parent 10 0 R /Prev " + prev + b" /Next " + nxt
            + f" /Dest [{page_objs[i]} 0 R /Fit] >>".encode()
        )
    objects[11] = b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>"

    out = bytearray(b"%PDF-1.7\n%\xe2\xe3\xcf\xd3\n")
    offsets: dict[int, int] = {}
    for number in sorted(objects):
        offsets[number] = len(out)
        out += f"{number} 0 obj\n".encode() + objects[number] + b"\nendobj\n"
    xref_at = len(out)
    count = max(objects) + 1
    out += f"xref\n0 {count}\n".encode() + b"0000000000 65535 f \n"
    for number in range(1, count):
        if number in offsets:
            out += f"{offsets[number]:010d} 00000 n \n".encode()
        else:
            out += b"0000000000 65535 f \n"
    out += f"trailer\n<< /Size {count} /Root 1 0 R >>\nstartxref\n{xref_at}\n%%EOF\n".encode()
    return bytes(out)


def ids(transport: Transport, home: str) -> dict[str, str]:
    raw = transport.read(f"{home}/{DEMO_STATE}") or ""
    values = {}
    for line in raw.splitlines():
        if "=" in line:
            key, _, value = line.partition("=")
            values[key.strip()] = value.strip()
    return values


def add(transport: Transport, home: str, *, no_restart: bool, dry_run: bool) -> None:
    current = ids(transport, home)
    if current.get("doc"):
        info("测试条目已存在")
        return
    if not transport.exists(f"{home}/{LIBRARY}"):
        raise RmpppCnError("找不到文档库目录，这不像是 reMarkable")

    folder = str(uuid.uuid4())
    doc = str(uuid.uuid4())
    pages = [str(uuid.uuid4()) for _ in range(3)]
    pdf = build_demo_pdf()
    now = int(time.time() * 1000)
    lib = f"{home}/{LIBRARY}"

    content = f"""{{
    "coverPageNumber": 0,
    "customZoomCenterX": 0,
    "customZoomCenterY": 936,
    "customZoomOrientation": "portrait",
    "customZoomPageHeight": 1872,
    "customZoomPageWidth": 1404,
    "customZoomScale": 1,
    "documentMetadata": {{}},
    "extraMetadata": {{}},
    "fileType": "pdf",
    "fontName": "",
    "formatVersion": 1,
    "lineHeight": -1,
    "orientation": "portrait",
    "originalPageCount": 3,
    "pageCount": 3,
    "pageTags": [],
    "pages": [
        "{pages[0]}",
        "{pages[1]}",
        "{pages[2]}"
    ],
    "redirectionPageMap": [0, 1, 2],
    "sizeInBytes": "{len(pdf)}",
    "tags": [],
    "textAlignment": "justify",
    "textScale": 1,
    "zoomMode": "fitToHeight"
}}
"""
    metadata = f"""{{
    "createdTime": "{now}",
    "lastModified": "{now}",
    "parent": "{folder}",
    "pinned": false,
    "source": "",
    "type": "DocumentType",
    "visibleName": "{DEMO_DOC_NAME}"
}}
"""
    folder_metadata = f"""{{
    "createdTime": "{now}",
    "lastModified": "{now}",
    "parent": "",
    "pinned": false,
    "source": "",
    "type": "CollectionType",
    "visibleName": "{DEMO_FOLDER_NAME}"
}}
"""

    if dry_run:
        info(f"将添加测试条目 {DEMO_FOLDER_NAME}/{DEMO_DOC_NAME}")
        return

    transport.sh(
        f"mkdir -p {q(lib)}/{q(doc)}.thumbnails {q(lib)}/{q(doc)}.highlights "
        f"{q(lib)}/{q(doc)}.textconversion",
        label="创建测试目录",
    )
    transport.put(f"{lib}/{doc}.pdf", pdf)
    transport.put(f"{lib}/{doc}.content", content.encode())
    transport.put(f"{lib}/{doc}.local", b'{\n    "contentFormatVersion": 2\n}\n')
    transport.put(f"{lib}/{doc}.pagedata", b"Blank\nBlank\nBlank\n")
    transport.put(f"{lib}/{doc}.metadata", metadata.encode())
    transport.put(f"{lib}/{folder}.metadata", folder_metadata.encode())
    transport.put(f"{home}/{DEMO_STATE}", f"folder={folder}\ndoc={doc}\n".encode())

    if not no_restart:
        active, _ = restart_ui(transport, home)
        if not active:
            warn("xochitl 没有回到 active，请检查平板")
    ok(f"已添加测试条目：{DEMO_FOLDER_NAME} / {DEMO_DOC_NAME}")


def remove(transport: Transport, home: str, *, no_restart: bool, dry_run: bool) -> None:
    current = ids(transport, home)
    doc, folder = current.get("doc"), current.get("folder")
    if not doc and not folder:
        info("没有可删除的测试条目")
        return
    if dry_run:
        info("将删除测试条目")
        return
    lib = f"{home}/{LIBRARY}"
    commands = []
    if doc:
        commands.append(
            "rm -rf " + " ".join(
                q(f"{lib}/{doc}{suffix}")
                for suffix in (
                    "", ".pdf", ".content", ".local", ".pagedata", ".metadata",
                    ".thumbnails", ".highlights", ".textconversion",
                )
            )
        )
    if folder:
        commands.append(f"rm -f {q(f'{lib}/{folder}.metadata')}")
    commands.append(f"rm -f {q(f'{home}/{DEMO_STATE}')}")
    commands.append(f"rmdir {q(f'{home}/.config/rmppp-cn')} 2>/dev/null || true")
    transport.sh("\n".join(commands), label="删除测试条目")
    if not no_restart:
        restart_ui(transport, home)
    ok("测试条目已删除")
