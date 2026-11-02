"""Advance active media timelines independently of document rendering visibility."""
from pathlib import Path
import json
import subprocess
from compile_inputs import authenticate, load, sha
SOURCE = '4d5284273e5a60dce741463220c82834c76e83e2376cb18677c1861c0a731781'
OLD = '''    // AD-HOC: Update all the displayed video frames on HTMLMediaElements in documents' pages.
    for (auto& document : docs)
        document->page().update_all_media_element_video_sinks();
'''
NEW = '''    // Media time, timeupdate and ended remain active in background pages.
    // Page owns all its media elements, including those in nested documents.
    auto media_documents = documents_in_this_event_loop_matching([](auto const& document) {
        return document.is_fully_active() && !document.is_decoded_svg()
            && document.navigable() && document.navigable()->is_traversable();
    });
    for (auto& document : media_documents)
        document->page().update_all_media_element_video_sinks();
'''

def patch(text):
    if text.count(OLD) != 1: raise ValueError('unique media timeline update required')
    text = text.replace(OLD, NEW)
    old = '        queue_global_task(Task::Source::Rendering, *navigable->active_window(), *m_rendering_task_function);'
    if text.count(old) != 1: raise ValueError('unique rendering task dispatch required')
    return text.replace(old, '''        // update_the_rendering visits every eligible document in this event loop.
        // Own the task at loop level: closing the first eligible window must not
        // cancel rendering for the remaining windows.
        queue_a_task(Task::Source::Rendering, this, nullptr, *m_rendering_task_function);
        break;''')

def compile_event_loop(database, output, arch, environment):
    row, flags, _ = load(database, arch)
    authenticate(flags)
    heaps = [r for r in json.loads(Path(database).read_text()) if r['file'].endswith('/LibGC/Heap.cpp')]
    if len(heaps) != 1: raise ValueError('one native engine source root required')
    source = Path(heaps[0]['file']).parent.parent/'LibWeb/HTML/EventLoop/EventLoop.cpp'
    if sha(source) != SOURCE: raise ValueError('EventLoop SDK source changed')
    generated = Path(output)/'EventLoop.cpp'; generated.write_text(patch(source.read_text()))
    obj = Path(output)/'EventLoop.o'
    flags[flags.index('-c')+1] = str(generated); flags[flags.index('-o')+1] = str(obj)
    command = ['ccache', *flags]
    (Path(output)/'EventLoop-command.json').write_text(json.dumps(command, indent=2)+'\n')
    subprocess.run(command, cwd=row['directory'], env=environment, check=True)
    return dict(source=sha(source), recipe=sha(__file__), generated=sha(generated), object=sha(obj))
