"""Build identical Fontconfig family selection for every native architecture."""
import hashlib
import json
from pathlib import Path
import shlex
import subprocess
from compile_inputs import authenticate,sha,target
UPSTREAM='4643869e07d1b0b09d5226d60bd70106da24d4ee8d60ceeea176e0b3df3e953a'
CANONICAL='62cbdd3039e58ea0ddba852cb764e3eee02daf1996876eb3caf2e4808a8fc91b'
OLD='''    FcPattern* pattern = FcNameParse(reinterpret_cast<FcChar8 const*>(pattern_string));
    VERIFY(pattern);'''
NEW='''    // Generic family is a literal name, not Fontconfig's name-pattern syntax:
    // an unescaped hyphen in "sans-serif" otherwise starts the size field.
    FcPattern* pattern = FcPatternCreate();
    VERIFY(pattern);
    VERIFY(FcPatternAddString(pattern, FC_FAMILY, reinterpret_cast<FcChar8 const*>(pattern_string)));'''

def normalize(text):
    digest=hashlib.sha256(text.encode()).hexdigest()
    if digest==UPSTREAM:
        if text.count(OLD)!=1:raise ValueError('unique Fontconfig pattern construction required')
        text=text.replace(OLD,NEW)
    elif digest!=CANONICAL:raise ValueError('font selection SDK source changed')
    if hashlib.sha256(text.encode()).hexdigest()!=CANONICAL:raise ValueError('font selection normalization differs')
    return text

def compile_fonts(database,output,arch,environment):
    rows=[r for r in json.loads(Path(database).read_text()) if r['file'].endswith('/LibWebView/Plugins/FontPlugin.cpp')]
    if len(rows)!=1:raise ValueError('one FontPlugin compile command required')
    row=rows[0];flags=shlex.split(row['command']);target(flags,arch);authenticate(flags)
    if '-DUSE_FONTCONFIG=1' not in flags:raise ValueError('native font selection requires Fontconfig')
    source=Path(row['file']);generated=Path(output)/'FontPlugin.cpp'
    generated.write_text(normalize(source.read_text()))
    obj=Path(output)/'FontPlugin.o'
    flags[flags.index('-c')+1]=str(generated);flags[flags.index('-o')+1]=str(obj)
    command=['ccache',*flags]
    (Path(output)/'FontPlugin-command.json').write_text(json.dumps(command,indent=2)+'\n')
    subprocess.run(command,cwd=row['directory'],env=environment,check=True)
    return dict(source=sha(source),recipe=sha(__file__),generated=sha(generated),object=sha(obj))

FONT_COMPUTER='ea4c05ae4c4a6020461005f197a46a6b266f7f04f6840c84de9a08bf70e8ca77'
def compile_font_computer(database,output,arch,environment):
    from compile_inputs import load
    row,flags,_=load(database,arch);authenticate(flags)
    roots=[r for r in json.loads(Path(database).read_text()) if r['file'].endswith('/LibGC/Heap.cpp')]
    if len(roots)!=1:raise ValueError('one engine source root required')
    source=Path(roots[0]['file']).parent.parent/'LibWeb/CSS/FontComputer.cpp'
    if sha(source)!=FONT_COMPUTER:raise ValueError('font computer SDK source changed')
    old='            other_font_list = find_font(family->as_custom_ident().custom_ident());'
    new='''            auto const& name = family->as_custom_ident().custom_ident();
            // The pinned parser stores system-ui as an unquoted identifier.
            // Resolve its generic semantics before named-family lookup, using
            // the same weight/slope/variation matching as other UI generics.
            // Quoted "system-ui" remains an ordinary named font above.
            if (name.bytes_as_string_view().equals_ignoring_ascii_case("system-ui"sv))
                other_font_list = find_generic_font(Keyword::UiSansSerif);
            else
                other_font_list = find_font(name);'''
    text=source.read_text()
    if text.count(old)!=1:raise ValueError('unique custom font family resolution required')
    generated=Path(output)/'FontComputer.cpp';generated.write_text(text.replace(old,new).replace('#include "FontComputer.h"','#include <LibWeb/CSS/FontComputer.h>'))
    obj=Path(output)/'FontComputer.o'
    flags[flags.index('-c')+1]=str(generated);flags[flags.index('-o')+1]=str(obj)
    command=['ccache',*flags]
    (Path(output)/'FontComputer-command.json').write_text(json.dumps(command,indent=2)+'\n')
    subprocess.run(command,cwd=row['directory'],env=environment,check=True)
    return dict(source=sha(source),recipe=sha(__file__),generated=sha(generated),object=sha(obj))
