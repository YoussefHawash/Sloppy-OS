#!/usr/bin/env python3
"""Independently check boot image section boundaries, checksum and DTBH selector."""
import argparse
from hashlib import sha1, sha256
from pathlib import Path


def check(ok, message):
    if not ok:
        raise ValueError(message)


parser = argparse.ArgumentParser(description=__doc__)
for name in ("image", "kernel", "ramdisk", "dtb"):
    parser.add_argument(name, type=Path)
parser.add_argument("--partition", choices=("boot", "recovery"), default="recovery")
args = parser.parse_args()
image, kernel, ramdisk, dtb = (p.read_bytes() for p in
                              (args.image, args.kernel, args.ramdisk, args.dtb))
board, capacity = {
    "boot": (b"SRPPB02B004KU", 32 * 1024 * 1024),
    "recovery": (b"SRPPB02B004RU", 38 * 1024 * 1024),
}[args.partition]


def word(data, offset):
    return int.from_bytes(data[offset:offset + 4], "little")


check(image[:8] == b"ANDROID!" and image[48:64].rstrip(b"\0") == board,
      "wrong board header")
check(len(image) <= capacity and word(image, 36) == 2048, "invalid image capacity")
check([word(image, i) for i in (12, 20, 28, 32, 44)] ==
      [0x10008000, 0x11000000, 0x10f00000, 0x10000100, 0x10040142],
      "unexpected stock header values")
cursor = 2048
payloads = []
for field in (8, 16, 24, 40):
    end = cursor + word(image, field)
    following = (end + 2047) & ~2047
    check(following <= len(image) and not any(image[end:following]), "invalid section padding")
    payloads.append(image[cursor:end])
    cursor = following
check(payloads[:3] == [kernel, ramdisk, b""], "kernel or ramdisk does not match")
check(image[cursor:] == b"SEANDROIDENFORCE", "invalid marker")
digest = sha1()
for field, payload in zip((8, 16, 24, 40), payloads):
    digest.update(payload)
    digest.update(image[field:field + 4])
check(image[576:608] == digest.digest() + bytes(12), "wrong image ID")
table = payloads[3]
check(table[:4] == b"DTBH" and word(table, 4) == 2 and word(table, 8) == 1,
      "expected a single DTBH v2 entry")
check([word(table, i) for i in range(12, 44, 4)] ==
      [7870, 20646, 561349850, 7, 255, 2048, len(table) - 2048, 32],
      "invalid revision 7 entry")
check(not any(table[44:2048]) and table[2048:2048 + len(dtb)] == dtb and
      not any(table[2048 + len(dtb):]), "DTB mismatch or invalid padding")
print(f"Verified {len(image):,} bytes, SHA-256 {sha256(image).hexdigest()}")
