"""Keep GPU page backing stores on the compositor-owned surface pool."""
import json
from pathlib import Path
import shlex
import subprocess
from compile_inputs import authenticate, target, sha
SOURCE='187bd1883274eaf06b4549fc827fbe292e1d144657852055773d3b5c77e5e45a'
ANCHOR='void BackingStoreManager::reallocate_backing_stores(Gfx::IntSize size)\n{'

def patch(text):
    if text.count(ANCHOR)!=1: raise ValueError('unique backing-store allocation required')
    return '#include <AK/Types.h>\nextern "C" u32 aluminos_gpu_v1_enabled(u64);\n'+text.replace(ANCHOR,ANCHOR+'''
    if (aluminos_gpu_v1_enabled(m_navigable->page().client().id())) {
        // The native GPU task owns the bounded surface pool. In particular, do
        // not allocate CPU front/back bitmaps merely to trigger a paint callback.
        m_allocated_size = size;
        return;
    }''')

def compile_backing(database,output,environment):
    rows=[r for r in json.loads(Path(database).read_text()) if r['file'].endswith('/LibWeb/Painting/BackingStoreManager.cpp')]
    if len(rows)!=1: raise ValueError('one backing-store compile command required')
    row=rows[0];flags=shlex.split(row['command']);target(flags,'x86_64');authenticate(flags)
    source=Path(row['file'])
    if sha(source)!=SOURCE: raise ValueError('BackingStoreManager SDK source changed')
    generated=Path(output)/'BackingStoreManager.cpp';generated.write_text(patch(source.read_text()))
    obj=Path(output)/'BackingStoreManager.o'
    flags[flags.index('-c')+1]=str(generated);flags[flags.index('-o')+1]=str(obj)
    subprocess.run(['ccache',*flags],cwd=row['directory'],env=environment,check=True)
    return dict(source=sha(source),recipe=sha(__file__),generated=sha(generated),object=sha(obj))
