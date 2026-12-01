#!/usr/bin/env python3
"""Wrap the revision 7 kernel and DTB in the observed stock BOOT or RECOVERY layout."""
import argparse
import gzip
import hashlib
from pathlib import Path
import struct
import subprocess

PAGE = 2048
MARKER = b"SEANDROIDENFORCE"
PARTITIONS = {
    "boot": (b"SRPPB02B004KU", 32 * 1024 * 1024),
    "recovery": (b"SRPPB02B004RU", 38 * 1024 * 1024),
}
OBSERVED_KERNEL_ADDRESS = 0x40080000
OBSERVED_INITRD_ADDRESS = 0x43000000


def pad(data):
    return data + bytes(-len(data) % PAGE)


def image_id(sections):
    digest = hashlib.sha1()
    for data in sections:
        digest.update(data)
        digest.update(struct.pack("<I", len(data)))
    return digest.digest() + bytes(12)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("kernel", "ramdisk", "dtb", "output"):
        parser.add_argument(name, type=Path)
    parser.add_argument("--partition", choices=PARTITIONS, default="recovery")
    args = parser.parse_args()
    project = Path(__file__).resolve().parents[1]
    template = (project / f"stock/{args.partition}.img").read_bytes()
    board, capacity = PARTITIONS[args.partition]
    kernel = args.kernel.read_bytes()
    ramdisk = args.ramdisk.read_bytes()
    dtb = args.dtb.read_bytes()

    if template[:8] != b"ANDROID!" or template[48:64].rstrip(b"\0") != board:
        raise ValueError(f"expected the original SM-T585 {args.partition} header")
    if struct.unpack_from("<I", template, 36)[0] != PAGE:
        raise ValueError("unexpected stock page size")
    if kernel[56:60] != b"ARMd" or not gzip.decompress(ramdisk).startswith(b"070701"):
        raise ValueError("expected ARM64 Image and gzipped newc initramfs")
    offset, span, flags = struct.unpack_from("<QQQ", kernel, 8)
    if not span or max(span, len(kernel)) > OBSERVED_INITRD_ADDRESS - OBSERVED_KERNEL_ADDRESS:
        raise ValueError("kernel memory footprint could overlap the observed initramfs")
    if offset >= 2 * 1024 * 1024 or flags & 1:
        raise ValueError("unexpected ARM64 image alignment or byte order")
    for property_name, expected in (("model_info-chip", 7870),
                                    ("model_info-hw_rev", 7),
                                    ("model_info-hw_rev_end", 255)):
        value = subprocess.check_output(("fdtget", "-t", "u", str(args.dtb),
                                         "/", property_name), text=True)
        if int(value) != expected:
            raise ValueError(f"unexpected {property_name}")

    old_dt = (project / "stock/stock-components/dt").read_bytes()
    if struct.unpack_from("<4sII", old_dt) != (b"DTBH", 2, 5):
        raise ValueError("unexpected stock DTBH")
    chip, platform, subtype, low, high, _, _, space = struct.unpack_from(
        "<8I", old_dt, 12 + 4 * 32
    )
    if (chip, low, high, space) != (7870, 7, 255, 32):
        raise ValueError("unexpected stock revision 7 entry")

    padded_dtb = pad(dtb)
    table = struct.pack("<4sII8I", b"DTBH", 2, 1, chip, platform, subtype,
                        low, high, PAGE, len(padded_dtb), space)
    dtbh = pad(table) + padded_dtb
    sections = kernel, ramdisk, b"", dtbh
    header = bytearray(template[:PAGE])
    for field, data in zip((8, 16, 24, 40), sections):
        struct.pack_into("<I", header, field, len(data))
    header[64:576] = b"rdinit=/init loglevel=7".ljust(512, b"\0")
    header[576:608] = image_id(sections)
    image = bytes(header) + b"".join(map(pad, sections)) + MARKER
    if len(image) > capacity:
        raise ValueError(f"image exceeds the verified {args.partition} capacity")
    with args.output.open("xb") as output:
        output.write(image)
    print(f"{len(image):,} bytes, ARM64 offset={offset:#x}, footprint={span:#x}")
    print(f"SHA-256 {hashlib.sha256(image).hexdigest()}")


if __name__ == "__main__":
    main()
