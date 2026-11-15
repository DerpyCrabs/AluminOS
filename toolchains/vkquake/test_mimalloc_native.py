"""Run actual upstream mimalloc with the native whole-allocation adapter."""
import json
from pathlib import Path
import subprocess
import tempfile
from prepare import prepare, source_archive


def main():
    here=Path(__file__).resolve().parent
    root=here.parents[1]
    pin=json.loads((here/'source.json').read_text())
    with tempfile.TemporaryDirectory(prefix='mimalloc-',dir=root/'target') as temporary:
        work=Path(temporary);source=work/'source'
        prepare(source_archive(root,pin),source,pin)
        subprocess.run(['patch','--batch','--fuzz=0','-p1','-i',str(here/'mimalloc-native.patch')],cwd=source,check=True)
        binary=work/'check'
        subprocess.run(['cc','-std=gnu11','-O2','-D__aluminos__=1','-DMI_DEBUG=0',
                        '-I'+str(source/'Quake'),'-I'+str(source/'Quake/mimalloc'),
                        '-I'+str(root/'personality/libc/include'),'-pthread',
                        str(here/'fixtures/mimalloc-native.c'),'-o',str(binary)],check=True)
        subprocess.run([str(binary)],check=True,timeout=30)
        print('mimalloc native allocation, cross-thread free, reuse and exact teardown verified')


if __name__=='__main__':main()
