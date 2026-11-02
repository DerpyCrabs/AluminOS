"""Do not advance the mixer beyond available timestamped audio data."""
import json
from pathlib import Path
import subprocess
from compile_inputs import authenticate,load,sha
SOURCE='5a4891dacc0ec73a7328244eb8affdb3e9941163671daf8a694be1a5a594087a'
REWRITES=[
    ('    auto buffer_start = m_next_sample_to_write.load();',
     '    auto buffer_start = m_next_sample_to_write.load();\n    auto available_end = buffer_start;'),
    ('            auto first_sample_offset = current_block.timestamp_in_samples();',
     '''            auto first_sample_offset = current_block.timestamp_in_samples();
            // Timestamp gaps and silent source samples are real audio. Only an
            // absent source extent (EOF or starvation) stops the media clock.
            available_end = max(available_end, first_sample_offset + current_block_sample_count);'''),
    ('    m_next_sample_to_write += static_cast<i64>(sample_count);\n    return buffer;',
     '''    sample_count = min(sample_count, static_cast<size_t>(available_end - buffer_start));
    m_next_sample_to_write += static_cast<i64>(sample_count);
    return buffer.trim(sample_count * channel_count);'''),
]
def patch(text):
    for old,new in REWRITES:
        if text.count(old)!=1:raise ValueError('unique mixer extent boundary required')
        text=text.replace(old,new)
    return text

def compile_mixer(database,output,arch,environment):
    row,flags,_=load(database,arch);authenticate(flags)
    heaps=[r for r in json.loads(Path(database).read_text()) if r['file'].endswith('/LibGC/Heap.cpp')]
    if len(heaps)!=1:raise ValueError('one engine source root required')
    source=Path(heaps[0]['file']).parent.parent/'LibMedia/Sinks/AudioMixingSink.cpp'
    if sha(source)!=SOURCE:raise ValueError('mixer SDK source changed')
    generated=Path(output)/'AudioMixingSink.cpp'
    # The original file uses a sibling-local include.
    generated.write_text(patch(source.read_text()).replace('#include "AudioMixingSink.h"','#include <LibMedia/Sinks/AudioMixingSink.h>'))
    obj=Path(output)/'AudioMixingSink.o'
    flags[flags.index('-c')+1]=str(generated);flags[flags.index('-o')+1]=str(obj)
    command=['ccache',*flags]
    (Path(output)/'AudioMixingSink-command.json').write_text(json.dumps(command,indent=2)+'\n')
    subprocess.run(command,cwd=row['directory'],env=environment,check=True)
    return dict(source=sha(source),recipe=sha(__file__),generated=sha(generated),object=sha(obj))
