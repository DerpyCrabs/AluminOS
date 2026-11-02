"""Reuse context-free CSS syntax; instantiate a separate CSSOM per document."""
import json
from pathlib import Path
import subprocess
from compile_inputs import authenticate, load, sha
SOURCES = {
    'Parser.cpp': '6665562304adbf5290344004f80bee411fa97692a95904bc0dd2eaf974e015e1',
    'Parser.h': 'd51add485e8a0f8d51027447d3912954718f49fceba01aec45ecf7ef01d93b3f',
    'Helpers.cpp': '622bbf69af93254b6f12a6126f3c71a40042ce4885bef3ab5de563051f70971f',
}

def compile_cache(database, output, arch, environment):
    row, flags, _ = load(database, arch)
    authenticate(flags)
    heaps = [r for r in json.loads(Path(database).read_text()) if r['file'].endswith('/LibGC/Heap.cpp')]
    if len(heaps) != 1: raise ValueError('one engine source root required')
    source = Path(heaps[0]['file']).parent.parent/'LibWeb/CSS/Parser'
    for name, digest in SOURCES.items():
        if sha(source/name) != digest: raise ValueError(f'CSS SDK {name} changed')
    output = Path(output)
    include = output/'css-headers'
    header = include/'LibWeb/CSS/Parser/Parser.h'
    header.parent.mkdir(parents=True, exist_ok=True)
    text = (source/'Parser.h').read_text()
    anchor = '    static Parser create(ParsingParams const&, StringView input, StringView encoding = "utf-8"sv);'
    if text.count(anchor) != 1: raise ValueError('unique Parser factory required')
    header.write_text(text.replace(anchor, anchor+'\n    static GC::Ref<CSS::CSSStyleSheet> parse_cached_stylesheet(ParsingParams const&, StringView, Optional<::URL::URL>, GC::Ptr<MediaList>);'))
    recipe = Path(__file__).with_name('CssSyntaxCache.inc')
    implementations = {
        'CSSParser': (source/'Parser.cpp').read_text()+'\n'+recipe.read_text(),
        'CSSHelpers': (source/'Helpers.cpp').read_text().replace('CSS::Parser::Parser::create(context, css).parse_as_css_stylesheet(location, move(media_list))', 'CSS::Parser::Parser::parse_cached_stylesheet(context, css, location, move(media_list))'),
    }
    records = {'sources': SOURCES, 'recipe': sha(__file__), 'implementation': sha(recipe), 'header': sha(header)}
    for name, text in implementations.items():
        generated = output/(name+'.cpp'); generated.write_text(text)
        obj = output/(name+'.o')
        command = flags[:]
        command.insert(1, '-I'+str(include))
        command[command.index('-c')+1] = str(generated)
        command[command.index('-o')+1] = str(obj)
        command = ['ccache', *command]
        (output/(name+'-command.json')).write_text(json.dumps(command, indent=2)+'\n')
        subprocess.run(command, cwd=row['directory'], env=environment, check=True)
        records[name] = {'generated':sha(generated), 'object':sha(obj)}
    return records
