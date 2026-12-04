#!/usr/bin/env python3
"""Extract the two exact UVM allocation wrappers required by the EDU fixture."""
from __future__ import annotations
import hashlib,json,sys
from pathlib import Path
src,out,receipt=map(Path,sys.argv[1:4])
raw=src.read_text(encoding="utf-8")
def take(signature: str) -> str:
    start=raw.index(signature + '\n{')
    depth=0; opened=False
    for i in range(start,len(raw)):
        if raw[i]=='{': depth+=1;opened=True
        elif raw[i]=='}' and opened:
            depth-=1
            if depth==0:return raw[start:i+1]
    raise ValueError("unterminated function")
functions=[take('void *nv_rs_uvm_kvzalloc(size_t size)'),take('void nv_rs_uvm_kvfree(void *ptr)')]
expected=['void *nv_rs_uvm_kvzalloc(size_t size)\n{\n    return kvzalloc(size, GFP_KERNEL);\n}', 'void nv_rs_uvm_kvfree(void *ptr)\n{\n    kvfree(ptr);\n}']
if functions != expected: raise SystemExit('production UVM allocation wrapper changed; refuse guest extraction')
content='#include <linux/slab.h>\n\n'+'\n\n'.join(functions)+'\n'
out.write_text(content,encoding='utf-8')
receipt.write_text(json.dumps({'source':str(src),'source_sha256':hashlib.sha256(src.read_bytes()).hexdigest(),'functions':functions,'generated_sha256':hashlib.sha256(out.read_bytes()).hexdigest(),'scope':'Guest-only exact extraction; uses kernel kvzalloc/kvfree, no substitute allocator.'},indent=2)+'\n',encoding='utf-8')
