#!/usr/bin/env python3
"""Deterministic fixture generator for the store tree/archive contract.

The generated files are committed as bytes; the tests never run this script.
Running it again with the same Python/zstd version reproduces the same bytes:
every tar header has mtime/uid/gid 0, fixed names and content, and zstd uses a
fixed compression level. No network, no private keys, no random data.

Usage: python3 -I tests/fixtures/make.py

Outputs:
  tests/fixtures/*.tar.zst  archive fixtures (design/47 §9.4)
  tests/fixtures/*.zst      raw zstd frames (window/limit cases)
  contracts/fixtures/store/safe_rel_path.tsv  shared SafeRelPath vectors (§9.3)

Limit fixtures that would need huge files are synthesized:
  single_file_256mib.tar.zst  a tar header declaring 256 MiB + 1 byte, no data
  zstd_bomb.tar.zst           a frame header declaring a 2 GiB content size
  window_9mib.zst             a frame header with a 9 MiB window
The extractor rejects each from the header, before reading the body.
"""

from __future__ import annotations

import struct
import sys
from pathlib import Path

import compression.zstd as zstd

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[3]
TSV = ROOT / "contracts" / "fixtures" / "store" / "safe_rel_path.tsv"

BLOCK = 512
ZSTD_MAGIC = b"\x28\xb5\x2f\xfd"
ZSTD_LEVEL = 3

MIB = 1024 * 1024


def octal(value: int, width: int) -> bytes:
    text = f"{value:o}".encode("ascii")
    if len(text) >= width:
        raise ValueError(f"{value} does not fit in {width} octal bytes")
    return text + b"\0" * (width - len(text))


def tar_header(
    name: bytes,
    *,
    size: int = 0,
    mode: int = 0o644,
    typeflag: bytes = b"0",
    linkname: bytes = b"",
    uid: int = 0,
    gid: int = 0,
    mtime: int = 0,
    prefix: bytes = b"",
) -> bytes:
    if len(name) > 100:
        raise ValueError(f"name too long: {len(name)}")
    if len(prefix) > 155:
        raise ValueError(f"prefix too long: {len(prefix)}")
    if len(typeflag) != 1:
        raise ValueError("typeflag must be one byte")
    if len(linkname) > 100:
        raise ValueError("linkname too long")

    header = (
        name.ljust(100, b"\0")
        + octal(mode, 8)
        + octal(uid, 8)
        + octal(gid, 8)
        + octal(size, 12)
        + octal(mtime, 12)
        + b" " * 8
        + typeflag
        + linkname.ljust(100, b"\0")
        + b"ustar\0"
        + b"00"
        + b"\0" * 32
        + b"\0" * 32
        + octal(0, 8)
        + octal(0, 8)
        + prefix.ljust(155, b"\0")
        + b"\0" * 12
    )
    if len(header) != BLOCK:
        raise AssertionError(f"header is {len(header)} bytes")
    checksum = sum(header)
    return header[:148] + f"{checksum:06o}\0 ".encode("ascii") + header[156:]


def tar_entry(
    out: bytearray,
    name: bytes,
    data: bytes = b"",
    *,
    typeflag: bytes = b"0",
    mode: int = 0o644,
    linkname: bytes = b"",
    declared_size: int | None = None,
    prefix: bytes = b"",
) -> None:
    size = len(data) if declared_size is None else declared_size
    out += tar_header(
        name,
        size=size,
        mode=mode,
        typeflag=typeflag,
        linkname=linkname,
        prefix=prefix,
    )
    if declared_size is None:
        out += data
        padding = (-len(data)) % BLOCK
        out += b"\0" * padding


def close_tar(out: bytearray) -> bytes:
    out += b"\0" * (BLOCK * 2)
    return bytes(out)


def pax_record(key: str, value: str) -> bytes:
    body = f" {key}={value}\n".encode("utf-8")
    length = len(body) + 1
    while True:
        candidate = len(str(length).encode("ascii")) + len(body)
        if candidate == length:
            break
        length = candidate
    return str(length).encode("ascii") + body


def write_zstd(name: str, data: bytes) -> None:
    (HERE / name).write_bytes(zstd.compress(data, level=ZSTD_LEVEL))


def write_raw(name: str, data: bytes) -> None:
    (HERE / name).write_bytes(data)


def zstd_frame_header(*, window_descriptor: int | None, content_size: int | None) -> bytes:
    """Builds a zstd frame header followed by one empty last block."""
    descriptor = 0
    if content_size is not None:
        descriptor |= 0b11 << 6  # 8-byte frame content size
    if window_descriptor is not None:
        header = ZSTD_MAGIC + bytes([descriptor, window_descriptor])
    else:
        descriptor |= 1 << 5  # single segment
        header = ZSTD_MAGIC + bytes([descriptor])
    if content_size is not None:
        header += struct.pack("<Q", content_size)
    return header + b"\x01\x00\x00"  # last block, raw, zero bytes


def build_valid() -> bytes:
    out = bytearray()
    tar_entry(out, b"plugin.toml", b'[plugin]\nid = "com.example.demo"\nversion = "1.0.0"\napi_level = 1\n')
    tar_entry(out, b"assets/", typeflag=b"5", mode=0o755)
    tar_entry(out, b"assets/icon.bin", b"\x89PNG\r\n\x1a\nfixture")
    tar_entry(out, b"run", b"#!/bin/sh\nexit 0\n", mode=0o755)
    return close_tar(out)


def build_symlink() -> bytes:
    out = bytearray()
    tar_entry(out, b"escape", typeflag=b"2", linkname=b"/etc/passwd")
    return close_tar(out)


def build_hardlink() -> bytes:
    out = bytearray()
    tar_entry(out, b"plugin.toml", b"id = \"com.example.demo\"\n")
    tar_entry(out, b"alias", typeflag=b"1", linkname=b"plugin.toml")
    return close_tar(out)


def build_pax_xattr() -> bytes:
    out = bytearray()
    records = pax_record("SCHILY.xattr.user.comment", "fixture")
    tar_entry(out, b"PaxHeaders/plugin.toml", records, typeflag=b"x")
    tar_entry(out, b"plugin.toml", b"id = \"com.example.demo\"\n")
    return close_tar(out)


def build_setuid() -> bytes:
    out = bytearray()
    tar_entry(out, b"rooted", b"#!/bin/sh\n", mode=0o4755)
    return close_tar(out)


def build_setgid() -> bytes:
    out = bytearray()
    tar_entry(out, b"grouped", b"#!/bin/sh\n", mode=0o2755)
    return close_tar(out)


def build_sticky() -> bytes:
    out = bytearray()
    tar_entry(out, b"sticky/", typeflag=b"5", mode=0o1755)
    return close_tar(out)


def build_fifo() -> bytes:
    out = bytearray()
    tar_entry(out, b"pipe", typeflag=b"6", mode=0o644)
    return close_tar(out)


def build_socket() -> bytes:
    out = bytearray()
    tar_entry(out, b"sock", typeflag=b"s", mode=0o644)
    return close_tar(out)


def build_char_device() -> bytes:
    out = bytearray()
    tar_entry(out, b"null", typeflag=b"3", mode=0o666)
    return close_tar(out)


def build_block_device() -> bytes:
    out = bytearray()
    tar_entry(out, b"disk", typeflag=b"4", mode=0o660)
    return close_tar(out)


def build_gnu_long_name() -> bytes:
    out = bytearray()
    tar_entry(out, b"././@LongLink", b"long-name\0", typeflag=b"L")
    tar_entry(out, b"file", b"payload")
    return close_tar(out)


def build_gnu_sparse() -> bytes:
    out = bytearray()
    tar_entry(out, b"sparse", typeflag=b"S", mode=0o644)
    return close_tar(out)


def build_directory_data() -> bytes:
    out = bytearray()
    tar_entry(out, b"dir/", b"unexpected", typeflag=b"5", mode=0o755)
    return close_tar(out)


def build_paths() -> dict[str, bytes]:
    out = bytearray()
    tar_entry(out, b"A.txt", b"upper")
    tar_entry(out, b"a.txt", b"lower")
    case_collision = close_tar(out)

    out = bytearray()
    tar_entry(out, "\u00e9.txt".encode("utf-8"), b"nfc")
    tar_entry(out, "e\u0301.txt".encode("utf-8"), b"nfd")
    nfc_nfd = close_tar(out)

    out = bytearray()
    tar_entry(out, b"same.txt", b"one")
    tar_entry(out, b"same.txt", b"two")
    duplicate = close_tar(out)

    out = bytearray()
    tar_entry(out, b"/etc/passwd", b"absolute")
    absolute = close_tar(out)

    out = bytearray()
    tar_entry(out, b"../escape", b"dotdot")
    dotdot = close_tar(out)

    out = bytearray()
    tar_entry(out, b"a\\b", b"backslash")
    backslash = close_tar(out)

    out = bytearray()
    tar_entry(out, b"\xffname", b"non-utf8")
    non_utf8 = close_tar(out)

    return {
        "case_collision.tar.zst": case_collision,
        "nfc_nfd_collision.tar.zst": nfc_nfd,
        "duplicate_path.tar.zst": duplicate,
        "absolute_path.tar.zst": absolute,
        "dotdot.tar.zst": dotdot,
        "backslash.tar.zst": backslash,
        "non_utf8.tar.zst": non_utf8,
    }


def build_entry_count() -> bytes:
    out = bytearray()
    for index in range(10_001):
        tar_entry(out, f"d{index:05d}/".encode("ascii"), typeflag=b"5", mode=0o755)
    return close_tar(out)


def build_single_file_256mib() -> bytes:
    out = bytearray()
    tar_entry(out, b"huge.bin", declared_size=256 * MIB + 1)
    return close_tar(out)


def build_ratio_101() -> bytes:
    out = bytearray()
    tar_entry(out, b"zeros.bin", b"\0" * MIB)
    return close_tar(out)


def escape_field(value: str) -> str:
    return (
        value.replace("\\", "\\\\")
        .replace("\0", "\\0")
        .replace("\t", "\\t")
        .replace("\n", "\\n")
        .replace("\r", "\\r")
    )


def safe_rel_path_rows() -> list[tuple[str, bool, str]]:
    component_255 = "c" * 255
    component_256 = "c" * 256
    path_4096 = "/".join(["c" * 255] * 15 + ["d" * 254, "e"])
    path_4097 = "/".join(["c" * 255] * 15 + ["d" * 254, "ee"])
    if len(path_4096) != 4096 or len(path_4097) != 4097:
        raise AssertionError((len(path_4096), len(path_4097)))

    return [
        ("a.txt", True, "a.txt"),
        ("./a.txt", True, "a.txt"),
        ("././a.txt", True, "a.txt"),
        ("assets/icon.png", True, "assets/icon.png"),
        ("a/b/c", True, "a/b/c"),
        ("a b.txt", True, "a b.txt"),
        ("a\tb.txt", True, "a\tb.txt"),
        ("a\nb.txt", True, "a\nb.txt"),
        ("~/notes.txt", True, "~/notes.txt"),
        ("a/b..", True, "a/b.."),
        ("...", True, "..."),
        ("\u00e9.txt", True, "\u00e9.txt"),
        ("e\u0301.txt", True, "e\u0301.txt"),
        (component_255, True, component_255),
        (path_4096, True, path_4096),
        ("", False, ""),
        (".", False, ""),
        ("..", False, ""),
        ("/abs", False, ""),
        ("//abs", False, ""),
        ("../x", False, ""),
        ("a/../../b", False, ""),
        ("a/./b", False, ""),
        ("a//b", False, ""),
        ("a/", False, ""),
        ("a\\b", False, ""),
        ("a\0b", False, ""),
        (component_256, False, ""),
        (path_4097, False, ""),
    ]


def write_tsv() -> None:
    lines = [
        "# safe_rel_path.tsv — shared SafeRelPath vectors (design/47 §9.3, N5).",
        "# Columns: input<TAB>accept<TAB>normalized.",
        "# accept: 1 = parsed, 0 = rejected. Escapes in fields: \\\\ \\0 \\t \\n \\r.",
        "# UTF-8 is literal and is never normalized (NFC and NFD rows differ).",
    ]
    for value, accept, normalized in safe_rel_path_rows():
        lines.append(
            "\t".join(
                [escape_field(value), "1" if accept else "0", escape_field(normalized)]
            )
        )
    TSV.parent.mkdir(parents=True, exist_ok=True)
    TSV.write_text("\n".join(lines) + "\n", encoding="utf-8", newline="\n")


def main() -> int:
    fixtures: dict[str, bytes] = {
        "valid.tar.zst": build_valid(),
        "symlink.tar.zst": build_symlink(),
        "hardlink.tar.zst": build_hardlink(),
        "pax_xattr.tar.zst": build_pax_xattr(),
        "setuid.tar.zst": build_setuid(),
        "setgid.tar.zst": build_setgid(),
        "sticky.tar.zst": build_sticky(),
        "fifo.tar.zst": build_fifo(),
        "socket.tar.zst": build_socket(),
        "char_device.tar.zst": build_char_device(),
        "block_device.tar.zst": build_block_device(),
        "gnu_long_name.tar.zst": build_gnu_long_name(),
        "gnu_sparse.tar.zst": build_gnu_sparse(),
        "directory_data.tar.zst": build_directory_data(),
        "entry_count_10001.tar.zst": build_entry_count(),
        "single_file_256mib.tar.zst": build_single_file_256mib(),
        "ratio_101.tar.zst": build_ratio_101(),
    }
    fixtures.update(build_paths())

    for name, data in fixtures.items():
        write_zstd(name, data)

    write_raw(
        "zstd_bomb.tar.zst",
        zstd_frame_header(window_descriptor=0x50, content_size=2 * 1024 * MIB),
    )
    write_raw(
        "window_9mib.zst",
        zstd_frame_header(window_descriptor=(13 << 3) | 1, content_size=None),
    )
    write_tsv()
    print(f"wrote {len(fixtures) + 2} fixtures and {TSV.relative_to(ROOT)}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
