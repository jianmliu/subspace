#!/usr/bin/env python3
"""Count RV32IM instructions for one schoolbook n-bit x n-bit multiplication (bigmul.c).

Build and run (clang and ld.lld with RISC-V support; `pip install unicorn`):

    clang --target=riscv32 -march=rv32im -mabi=ilp32 -O2 -ffreestanding -nostdlib -fno-builtin -c bigmul.c -o bigmul.o
    ld.lld -m elf32lriscv -e run_init -Ttext=0x10000 -o bigmul.elf bigmul.o
    python3 count_mul.py bigmul.elf

Measured with clang 18.1.3 and unicorn 2.1.4 (bits: instructions):
64: 122, 128: 350, 256: 1190, 512: 4406, 1024: 16982, 1536: 37750,
2048: 66710, 3072: 149206, 4096: 264470. These feed RV_MUL in vdf_proto.py.
"""
import sys, importlib.util
import os
ELF = sys.argv[1] if len(sys.argv) > 1 else 'bigmul.elf'
here = os.path.dirname(os.path.abspath(__file__))
spec = importlib.util.spec_from_file_location("ci", os.path.join(here, "..", "aes_riscv", "count_instructions.py"))
ci = importlib.util.module_from_spec(spec)
sys.argv = [sys.argv[0]]
spec.loader.exec_module(ci)
from unicorn import *
from unicorn.riscv_const import *
is64,segs,syms=ci.load(ELF)
def calls(n):
    uc=Uc(UC_ARCH_RISCV,UC_MODE_RISCV32); uc.mem_map(0,0x400000)
    for va,b,ms in segs: uc.mem_write(va,b)
    cnt=[0]; uc.hook_add(UC_HOOK_CODE,lambda u,a,s,d: cnt.__setitem__(0,cnt[0]+1))
    STOP=0x3ff000
    for name,arg in (('run_init',0),('run_mul',n)):
        uc.reg_write(UC_RISCV_REG_SP,0x3f0000); uc.reg_write(UC_RISCV_REG_RA,STOP); uc.reg_write(UC_RISCV_REG_A0,arg)
        if name=='run_mul': cnt[0]=0
        uc.emu_start(syms[name],STOP)
    return cnt[0]
for bits in (64,128,256,512,1024,1536,2048,3072,4096):
    n=bits//32
    print(bits, calls(n))
