"""Compile native frame capture and embedded-document URL semantics."""
import json
from pathlib import Path
import shlex
import subprocess
from compile_inputs import authenticate, target, sha
SOURCE='b4475e38605a805cac27a5ff875c73ee6a15440dd441ca31c4fe20e5245a5742'
CALL='    m_rendering_thread.update_display_list(*display_list, move(scroll_state_snapshot_by_display_list));'
def patch(text):
    if text.count(CALL)!=1:raise ValueError('unique display-list submission required')
    anchor = '    response->url_list().append(URL::about_srcdoc());'
    if text.count(anchor) != 1: raise ValueError('unique embedded document response required')
    text = text.replace(anchor, '''    // Embedded top-level app documents carry their real URL in the history
    // entry. iframe srcdoc and Page::load_html still use about:srcdoc.
    // Derive origin, base URL and the environment from the same URL as history.
    response->url_list().append(entry->url());''')
    return '#include "FrameCapture.h"\n'+text.replace(CALL,'''    auto native_viewport = page().css_to_device_rect(viewport_rect()).to_type<int>();
    NativeRecordingScope recording_scope(page().client().id(), native_viewport.width(), native_viewport.height());
'''+CALL)
def compile_recording(database,output,arch,environment,gpu=False):
    rows=[r for r in json.loads(Path(database).read_text()) if r['file'].endswith('/LibWeb/HTML/Navigable.cpp')]
    if len(rows)!=1:raise ValueError('one Navigable compile command required')
    row=rows[0];flags=shlex.split(row['command']);target(flags,arch);authenticate(flags)
    if gpu: flags.insert(1,'-DALUMINOS_GPU_SURFACES=1')
    source=Path(row['file'])
    if sha(source)!=SOURCE:raise ValueError('Navigable SDK source changed')
    generated=Path(output)/'Navigable.cpp';generated.write_text(patch(source.read_text()))
    obj=Path(output)/'Navigable.o'
    flags.insert(1,'-I'+str(Path(__file__).resolve().parent))
    flags[flags.index('-c')+1]=str(generated);flags[flags.index('-o')+1]=str(obj)
    command=['ccache',*flags]
    (Path(output)/'Navigable-command.json').write_text(json.dumps(command,indent=2)+'\n')
    subprocess.run(command,cwd=row['directory'],env=environment,check=True)
    return dict(source=sha(source),recipe=sha(__file__),generated=sha(generated),object=sha(obj))
