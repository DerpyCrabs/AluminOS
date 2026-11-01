"""Observe standard User Timing marks without injecting privileged page bindings."""
import json
from pathlib import Path
import shlex
import subprocess
from compile_inputs import authenticate, target, sha
SOURCE='ecdc300d6866538348b0fc9e5338897f39d9997e6841cfacfc58fd71633ea454'
ANCHOR='    window_or_worker().add_performance_entry(entry);'

def patch(text):
    start=text.index('Performance::mark(');end=text.index('void Performance::clear_marks',start)
    body=text[start:end]
    if body.count(ANCHOR)!=1:raise ValueError('unique accepted performance mark required')
    replacement=ANCHOR+'''
    // Observe only successfully constructed marks from ordinary window realms.
    // Scalars enter the bounded native trace; no host capability is exposed.
    if (is<HTML::Window>(realm.global_object())) {
        auto& window = static_cast<HTML::Window&>(realm.global_object());
        u64 name_hash = 14695981039346656037ULL;
        for (auto byte : mark_name.bytes_as_string_view()) {
            name_hash ^= static_cast<u8>(byte);
            name_hash *= 1099511628211ULL;
        }
        aluminos_ux_trace_v1_record(22, window.associated_document().page().client().id(), name_hash, 0);
    }
'''
    return '#include "Trace.h"\n#include <LibWeb/Page/Page.h>\n'+text[:start]+body.replace(ANCHOR,replacement)+text[end:]

def compile_observer(database,output,arch,environment):
    rows=[r for r in json.loads(Path(database).read_text()) if r['file'].endswith('/LibWeb/HighResolutionTime/Performance.cpp')]
    if len(rows)!=1:raise ValueError('one Performance compile command required')
    row=rows[0];flags=shlex.split(row['command']);target(flags,arch);authenticate(flags)
    source=Path(row['file'])
    if sha(source)!=SOURCE:raise ValueError('Performance SDK source changed')
    generated=Path(output)/'Performance.cpp';generated.write_text(patch(source.read_text()))
    obj=Path(output)/'Performance.o'
    flags.insert(1,'-I'+str(Path(__file__).resolve().parent))
    flags[flags.index('-c')+1]=str(generated);flags[flags.index('-o')+1]=str(obj)
    command=['ccache',*flags]
    (Path(output)/'Performance-command.json').write_text(json.dumps(command,indent=2)+'\n')
    subprocess.run(command,cwd=row['directory'],env=environment,check=True)
    return dict(source=sha(source),recipe=sha(__file__),generated=sha(generated),object=sha(obj))
