#!/usr/bin/env python3
"""Release the fuel-gauge mutex around the charger STATUS callback.

The charger worker holds its own mutex while querying the fuel gauge. The
fuel-gauge STATUS callback used to hold the gauge mutex while querying the
charger: AB/BA deadlock. Drop/reacquire the gauge mutex around that external
callback, preserving arguments, return value, and all existing fallback logic.

Requires pyelftools and keystone-engine. Input is the exact packaged 1.8 module.
Existing sections are retained; replacement .text/.rela.text data is appended
and their ELF section headers redirected. No new symbols or imports are needed.
"""
import hashlib
import io
import struct
import sys
from elftools.elf.elffile import ELFFile
from keystone import Ks, KS_ARCH_ARM64, KS_MODE_LITTLE_ENDIAN

EXPECTED = 'c760ffd488dc555eacf127adc8c524585ee1a70d95d5b6a9c2557ed297bdb501'

def patch(data):
    if hashlib.sha256(data).hexdigest() != EXPECTED:
        raise ValueError('not the expected original fuel-gauge module')
    elf = ELFFile(io.BytesIO(data))
    sections = list(elf.iter_sections())
    text = elf.get_section_by_name('.text')
    rel = elf.get_section_by_name('.rela.text')
    sym = elf.get_section_by_name('.symtab')
    indices = {s.name: i for i, s in enumerate(sym.iter_symbols())}
    code = bytearray(text.data())
    assert struct.unpack_from('<I', code, 0x310)[0] == 0x94000000
    start = len(code)
    assert start % 4 == 0
    asm = Ks(KS_ARCH_ARM64, KS_MODE_LITTLE_ENDIAN)
    def assemble(s, at):
        return bytes(asm.asm(s, addr=at)[0])
    # All temporary stack storage is 16-byte aligned. x22 is the gauge object;
    # its mutex is at +16, as in the original function's lock/unlock paths.
    trampoline = assemble('''
        stp x0, x1, [sp, #-32]!
        str x2, [sp, #16]
        add x0, x22, #16
        bl .
        ldp x0, x1, [sp]
        ldr x2, [sp, #16]
        add sp, sp, #32
        bl .
        str x0, [sp, #-16]!
        add x0, x22, #16
        bl .
        ldr x0, [sp], #16
    ''', start) + assemble('b 0x314', start + 48)
    assert len(trampoline) == 52
    code[0x310:0x314] = assemble(f'b {start}', 0x310)
    code.extend(trampoline)
    relocations = bytearray()
    found = False
    for r in rel.iter_relocations():
        if r['r_offset'] == 0x310:
            assert sym.get_symbol(r['r_info_sym']).name == 'power_supply_get_property'
            found = True
            continue
        relocations.extend(struct.pack('<QQq', r['r_offset'], r['r_info'], r['r_addend']))
    assert found
    for off, name in [(12, 'mutex_unlock'), (28, 'power_supply_get_property'), (40, 'mutex_lock')]:
        relocations.extend(struct.pack('<QQq', start + off, (indices[name] << 32) | 283, 0))
    out = bytearray(data)
    for section, payload in [(text, code), (rel, relocations)]:
        align = max(section['sh_addralign'], 1)
        out.extend(b'\0' * (-len(out) % align))
        offset = len(out)
        out.extend(payload)
        idx = next(i for i, s in enumerate(sections) if s.name == section.name)
        header = elf['e_shoff'] + idx * elf['e_shentsize']
        struct.pack_into('<QQ', out, header + 24, offset, len(payload))
    return bytes(out)

if __name__ == '__main__':
    if len(sys.argv) != 3:
        sys.exit('usage: patch-lock-order.py original.ko patched.ko')
    result = patch(open(sys.argv[1], 'rb').read())
    open(sys.argv[2], 'wb').write(result)
    print(hashlib.sha256(result).hexdigest())
