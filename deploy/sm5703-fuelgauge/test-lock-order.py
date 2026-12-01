#!/usr/bin/env python3
"""Emulate the patched ARM64 callback boundary (pyelftools/keystone/unicorn)."""
import importlib.util
import io
import sys
from elftools.elf.elffile import ELFFile
from unicorn import Uc, UC_ARCH_ARM64, UC_MODE_ARM, UC_HOOK_CODE
from unicorn.arm64_const import *

spec = importlib.util.spec_from_file_location('patch', __file__.replace('test-lock-order.py', 'patch-lock-order.py'))
p = importlib.util.module_from_spec(spec)
spec.loader.exec_module(p)
original = open(sys.argv[1], 'rb').read()
patched = p.patch(original)
e = ELFFile(io.BytesIO(patched))
text = e.get_section_by_name('.text').data()
old = ELFFile(io.BytesIO(original))
# All other loadable sections, symbol metadata, and module versions stay intact.
for section in old.iter_sections():
    if section.name not in ('.text', '.rela.text'):
        assert section.data() == e.get_section_by_name(section.name).data()
try:
    p.patch(patched)
    raise AssertionError('patched input accepted')
except ValueError:
    pass
sym = e.get_section_by_name('.symtab')
relocs = {r['r_offset']: sym.get_symbol(r['r_info_sym']).name for r in e.get_section_by_name('.rela.text').iter_relocations()}
assert 0x310 not in relocs
for result in (0, 0xffffffea):
    u = Uc(UC_ARCH_ARM64, UC_MODE_ARM)
    base, stack = 0x100000, 0x200000
    u.mem_map(base, 0x10000)
    u.mem_write(base, text)
    u.mem_map(stack, 0x10000)
    sp = stack + 0x8000
    u.reg_write(UC_ARM64_REG_SP, sp)
    for reg, value in [(UC_ARM64_REG_X0, 0x1234), (UC_ARM64_REG_X1, 0), (UC_ARM64_REG_X2, 0x5678), (UC_ARM64_REG_X22, 0x9000), (UC_ARM64_REG_X19, 0x1234)]:
        u.reg_write(reg, value)
    calls = []
    def hook(uc, address, size, unused):
        name = relocs.get(address - base)
        if not name:
            return
        calls.append(name)
        if name == 'power_supply_get_property':
            assert calls == ['mutex_unlock', 'power_supply_get_property']
            assert [uc.reg_read(r) for r in (UC_ARM64_REG_X0, UC_ARM64_REG_X1, UC_ARM64_REG_X2)] == [0x1234, 0, 0x5678]
        else:
            assert uc.reg_read(UC_ARM64_REG_X0) == 0x9010
        # Simulate callees clobbering all caller-saved argument registers.
        for r in (UC_ARM64_REG_X0, UC_ARM64_REG_X1, UC_ARM64_REG_X2):
            uc.reg_write(r, 0xdead)
        if name == 'power_supply_get_property':
            uc.reg_write(UC_ARM64_REG_X0, result)
        uc.reg_write(UC_ARM64_REG_PC, address + 4)
    u.hook_add(UC_HOOK_CODE, hook)
    u.emu_start(base + 0x310, base + 0x314, count=100)
    assert calls == ['mutex_unlock', 'power_supply_get_property', 'mutex_lock']
    assert u.reg_read(UC_ARM64_REG_X0) == result
    assert u.reg_read(UC_ARM64_REG_SP) == sp
    assert u.reg_read(UC_ARM64_REG_X19) == 0x1234
    assert u.reg_read(UC_ARM64_REG_X22) == 0x9000
print('PASS: success/error returns, call ordering, argument/stack preservation, unchanged metadata, wrong-input rejection')
