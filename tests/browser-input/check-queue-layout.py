#!/usr/bin/env python3
"""Pinned LLVM19/x86 check of the real entry's inlined NativeView accessor.
Run on Spark with entry.o, NativeView.cpp.o and the pinned llvm-objdump path.
This is a focused binary regression check, not a general C++ ABI verifier.
"""
import re
import socket
import subprocess
import sys

assert socket.gethostname().split('.')[0]=='spark-a862'
entry,view,objdump=sys.argv[1:]
def code(path,marker):
    text=subprocess.check_output([objdump,'-d','--demangle',path],text=True)
    start=text.index(marker)
    return text[start:].split('Disassembly of section',1)[0]
entry_code=code(entry,'<(anonymous namespace)::enqueue(')
view_code=code(view,'<AluminOSBrowser::NativeView::input_event_queue()>:')
inline=int(re.search(r'addq\s+\$0x([0-9a-f]+), %rdi',entry_code)[1],16)
actual=int(re.search(r'leaq\s+0x([0-9a-f]+)\(%rdi\), %rax',view_code)[1],16)
print(f'entry queue offset={inline:#x}; actual NativeView queue offset={actual:#x}',flush=True)
assert inline==actual, 'stale NativeView layout in the entry archive'
