#!/usr/bin/env python3
"""Exercise the actual command against an unfinished previous render task."""
from pathlib import Path
import subprocess
import sys
source,output=map(Path,sys.argv[1:])
text=(source/'Quake/gl_vidsdl.c').read_text()
start=text.index('void SCR_ScreenShot_f (void)')
end=text.index('\nvoid VID_FocusGained',start)
command=text[start:end]
template=Path(__file__).with_name('fixtures').joinpath('screenshot-request.c').read_text()
output.mkdir(parents=True,exist_ok=True)
for label,body in [('fixed',command),('control',command.replace('\tGL_SynchronizeEndRenderingTask ();\n',''))]:
    c=output/(label+'.c');binary=output/label
    c.write_text(template.replace('/* COMMAND */',body))
    subprocess.run(['cc','-include','stdlib.h',str(c),'-o',str(binary)],check=True)
    with (output/(label+'.log')).open('wb') as log:
        result=subprocess.run([str(binary)],stdout=log,stderr=log)
    if (result.returncode==0)!=(label=='fixed'):raise RuntimeError(label+' screenshot ownership regression')
