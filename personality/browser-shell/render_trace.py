"""Carry a model watermark with the real renderer's queued display list.

Build the ordinary shell's renderer object before the immutable archive. This
replaces that member as a whole; it does not interpose calls or change the
public RenderingThread/PageClient ABI. Preserve the existing handoff repair.
"""
import hashlib
import importlib.util
import json
from pathlib import Path
import shlex
import subprocess
from compile_inputs import authenticate, target

ROOT = Path(__file__).resolve().parents[2]
SOURCE = {'x86_64': '89485d804ec6bd54566582cc4bd9afcb9a68375b81288bcbc562bdf924759995',
          'aarch64': '05fc3cd5e6b70f2c6435ffdf56235609ed89095082b6908c06db0cdcf54042a3'}


def sha(path):
    return hashlib.sha256(Path(path).read_bytes()).hexdigest()


def patch(text):
    def replace(old, new):
        nonlocal text
        if text.count(old) != 1: raise ValueError('unique renderer trace anchor required: ' + old)
        text = text.replace(old, new)
    replace('namespace Web::HTML {', '''#include "FrameCapture.h"
extern "C" u64 aluminos_ux_trace_v1_revision();
extern "C" u64 aluminos_ux_trace_v1_enter_frame(u64);

namespace Web::HTML {''')
    replace('    NonnullRefPtr<Painting::DisplayList> display_list;',
            '    NonnullRefPtr<Painting::DisplayList> display_list;\n    u64 model_revision;\n    NativeFrameCapture native_frame;')
    replace('                        m_cached_display_list = move(cmd.display_list);',
            '                        m_cached_display_list = move(cmd.display_list);\n                        m_model_revision = cmd.model_revision;\n                        m_native_frame = move(cmd.native_frame);')
    replace('    RefPtr<Painting::DisplayList> m_cached_display_list;',
            '    RefPtr<Painting::DisplayList> m_cached_display_list;\n    u64 m_model_revision { 0 };\n    NativeFrameCapture m_native_frame;')
    replace('UpdateDisplayListCommand { move(display_list), move(scroll_state_snapshot) }',
            'UpdateDisplayListCommand { move(display_list), aluminos_ux_trace_v1_revision(), NativeFrameCapture::capture(), move(scroll_state_snapshot) }')
    replace('''                    invoke_on_main_thread([this, viewport_rect, rendered_bitmap_id]() {
                        m_presentation_callback(viewport_rect, rendered_bitmap_id);
                    });''', '''                    auto model_revision = m_model_revision;
                    auto native_frame = m_native_frame;
                    invoke_on_main_thread([this, viewport_rect, rendered_bitmap_id, model_revision, native_frame = move(native_frame)]() {
                        NativeFrameScope frame_scope(native_frame);
                        auto previous = aluminos_ux_trace_v1_enter_frame(model_revision);
                        m_presentation_callback(viewport_rect, rendered_bitmap_id);
                        (void)aluminos_ux_trace_v1_enter_frame(previous);
                    });''')
    return text


def compile_renderer(database, output, arch, environment):
    rows = [r for r in json.loads(Path(database).read_text())
            if r['file'].endswith('/LibWeb/HTML/RenderingThread.cpp')]
    if len(rows) != 1: raise ValueError('one renderer compile command required')
    row = rows[0]; flags = shlex.split(row['command'])
    flags.insert(1,'-I'+str(Path(__file__).resolve().parent))
    target(flags, arch); authenticate(flags)
    source = Path(row['file'])
    if sha(source) != SOURCE[arch]: raise ValueError('renderer SDK source changed')
    if arch == 'aarch64':
        predecessor = ROOT/'toolchains/cxx/arm-browser/presentation-handoff/RenderingThread.cpp'
        text = predecessor.read_text()
        flags.insert(1, '-DALUMINOS_NATIVE_SURFACES=1')
    else:
        predecessor = ROOT/'toolchains/cxx/x86-presentation/prepare.py'
        spec = importlib.util.spec_from_file_location('renderer_handoff', predecessor)
        helper = importlib.util.module_from_spec(spec); spec.loader.exec_module(helper)
        text = helper.renderer(source.read_text())
    generated = Path(output)/'RenderingThread.cpp'
    generated.write_text(patch(text))
    obj = Path(output)/'RenderingThread.o'
    flags[flags.index('-c')+1] = str(generated)
    flags[flags.index('-o')+1] = str(obj)
    command = ['ccache', *flags]
    (Path(output)/'RenderingThread-command.json').write_text(json.dumps(command, indent=2)+'\n')
    subprocess.run(command, cwd=row['directory'], env=environment, check=True)
    return {'source':sha(source), 'predecessor':sha(predecessor), 'recipe':sha(__file__),
            'generated':sha(generated), 'object':sha(obj)}
