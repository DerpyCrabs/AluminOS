#!/usr/bin/env python3
"""Apply the native platform to an isolated nightly-2026-10-26 Rust library tree."""
import argparse
from pathlib import Path
import subprocess

def apply(library):
    here=Path(__file__).resolve().parent
    command=['patch','--batch','--force','--fuzz=0','-p1','-i',str(here/'std.patch')]
    if subprocess.run(command+['--dry-run','--reverse'],cwd=library,capture_output=True).returncode:
        subprocess.run(command+['--dry-run','--forward'],cwd=library,check=True)
        subprocess.run(command+['--forward'],cwd=library,check=True)
    modules={'alloc':'alloc','random':'random','futex':'sync/futex','error':'io/error','key':'thread_local/key','time':'time','thread':'thread','stdio':'stdio'}
    for source,module in modules.items():
        (library/'std/src/sys'/module/'aluminos.rs').write_bytes((here/(source+'.rs')).read_bytes())

if __name__=='__main__':
    parser=argparse.ArgumentParser()
    parser.add_argument('library',type=Path)
    apply(parser.parse_args().library)
