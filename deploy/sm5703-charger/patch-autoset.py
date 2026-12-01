#!/usr/bin/env python3
"""Patch the SM5703 charger module so wall chargers get their full input current.

The charger chip powers up with CNTL.AUTOSET (bit 4) set. In that mode it picks the
input current limit from its own port detection (about 700 mA on a wall charger
here) and ignores VBUSCNTL, so the driver's 1650 mA for a DCP never applies. With
the screen on the tablet then drains while "charging". The limit takes effect only
once AUTOSET is clear *and* VBUSCNTL is written again.

The module's source is gone (it was built from native-linux/hardware/v2, since
deleted), so this changes three instructions in the packaged binary:

  sm5703_enable  0x288  and w1, w0, #0x7         -> and w1, w0, #0x1f
                 0x294  and w0, w0, #0xfffffff8  -> and w0, w0, #0xffffffe0
      Enabling charging now writes CNTL[4:0] = 0b00101 (mode "charging on",
      AUTOSET off) instead of CNTL[2:0] = 5, and rewrites CNTL whenever AUTOSET
      is found set. CNTL bit 3 is undefined and reads 0; it is cleared too.
  sm5703_work    0x604  b.eq 0x620               -> nop
      VBUSCNTL is rewritten on every 10 s cycle while charging, not only when it
      differs, so the limit is applied after AUTOSET goes off.

Usage: patch-autoset.py <original sm5703-charger.ko> <output .ko>
"""
import hashlib
import struct
import sys

ORIGINAL_SHA256 = "c5e7577d8f93cebd5da908591b859d2f31b268d324483934e487178aecb78a3b"
TEXT_FILE_OFFSET = 0x48  # .text section offset in this exact file

# (offset in .text, original instruction, patched instruction)
PATCHES = [
    (0x288, 0x12000801, 0x12001001),  # and w1, w0, #0x7         -> #0x1f
    (0x294, 0x121D7000, 0x121B6800),  # and w0, w0, #0xfffffff8  -> #0xffffffe0
    (0x604, 0x540000E0, 0xD503201F),  # b.eq 620                 -> nop
]


def main() -> int:
    if len(sys.argv) != 3:
        print(__doc__.strip().splitlines()[-1], file=sys.stderr)
        return 2
    src, dst = sys.argv[1], sys.argv[2]
    data = bytearray(open(src, "rb").read())
    digest = hashlib.sha256(data).hexdigest()
    if digest != ORIGINAL_SHA256:
        print(f"{src}: sha256 {digest} is not the packaged module this patch is for", file=sys.stderr)
        return 1
    for off, old, new in PATCHES:
        at = TEXT_FILE_OFFSET + off
        (cur,) = struct.unpack_from("<I", data, at)
        if cur != old:
            print(f".text+{off:#x}: found {cur:#010x}, expected {old:#010x}", file=sys.stderr)
            return 1
        struct.pack_into("<I", data, at, new)
    open(dst, "wb").write(data)
    print(f"{dst}: sha256 {hashlib.sha256(data).hexdigest()}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
