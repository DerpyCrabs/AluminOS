"""Abort-aware parser waits, composed over the exact Document-join predecessor."""
import argparse, hashlib, importlib.util, json, os, shlex, subprocess
from pathlib import Path
HERE = Path(__file__).resolve().parent
PARENT = HERE.parent / 'document-destruction/prepare.py'
PARENT_PIN = '30612cbd359fc36fd0da11f553539e6b29e7c9ee80c1fc3cb239ca257ad0145d'
PARSER = 'HTML/Parser/HTMLParser.cpp'
PIN = '8257b5b7d316390a6e7c24250267e530196232bc490faf24f9ad9c291a3398e8'
CANCEL = 'document->has_been_destroyed() || (parser && parser->aborted())'
def sha(p): return hashlib.sha256(Path(p).read_bytes()).hexdigest()
def parent():
    if sha(PARENT) != PARENT_PIN: raise ValueError('exact join predecessor required')
    spec = importlib.util.spec_from_file_location('parser_join_parent', PARENT)
    m = importlib.util.module_from_spec(spec); spec.loader.exec_module(m); return m

def patch(text):
    if hashlib.sha256(text.encode()).hexdigest() != PIN: raise ValueError('exact native099 parser required')
    old = 'return !m_document->has_a_style_sheet_that_is_blocking_scripts() && the_script->is_ready_to_be_parser_executed();'
    if text.count(old) != 1: raise ValueError('unique blocking script wait required')
    text = text.replace(old, 'return m_aborted || (!m_document->has_a_style_sheet_that_is_blocking_scripts() && the_script->is_ready_to_be_parser_executed());')
    start = text.index('void HTMLParser::the_end('); end = text.index('\nvoid HTMLParser::process_using_the_rules_for', start)
    body = text[start:end]
    # Fragment parsing remains an unconditional early return. Null-parser normal
    # documents still finish loading; destruction is independently terminal.
    marker = '    if (parser && parser->m_parsing_fragment)\n        return;'
    if body.count(marker) != 1: raise ValueError('fragment preimage required')
    body = body.replace(marker, marker + '\n\n    if (' + CANCEL + ')\n        return;')
    waits = [
        'return document->scripts_to_execute_when_parsing_has_finished().first()->is_ready_to_be_parser_executed()\n                && !document->has_a_style_sheet_that_is_blocking_scripts();',
        'return document->scripts_to_execute_as_soon_as_possible().is_empty();',
        'return !document->anything_is_delaying_the_load_event();',
    ]
    for old in waits:
        prefix = 'main_thread_event_loop().spin_until(GC::create_function(heap, [document] {\n            ' if old == waits[0] else 'main_thread_event_loop().spin_until(GC::create_function(heap, [document] {\n        '
        indent = '        ' if old == waits[0] else '    '
        block = prefix + old + '\n' + indent + '}));'
        if body.count(block) != 1: raise ValueError('unique completion wait required')
        new = block.replace('[document]', '[document, parser]').replace(old, 'return ' + CANCEL + ' || (' + old[len('return '):-1] + ');')
        body = body.replace(block, new + '\n' + indent + 'if (' + CANCEL + ')\n' + indent + '    return;')
    # A queued completion task can outlive the parser that queued it.
    dom = 'GC::create_function(heap, [document] {'
    if body.count(dom) != 1: raise ValueError('unique DOMContentLoaded task required')
    body = body.replace(dom, 'GC::create_function(heap, [document, parser] {\n        if (' + CANCEL + ')\n            return;')
    load = 'GC::create_function(document->heap(), [document, parser] {'
    if body.count(load) != 1: raise ValueError('unique load task required')
    body = body.replace(load, load + '\n        if (' + CANCEL + ')\n            return;')
    return text[:start] + body + text[end:]

def transform(original):
    inherited = {k: v for k, v in original.items() if k != PARSER}
    result = parent().transform(inherited)
    result[PARSER] = patch(original[PARSER]); return result

def main():
    p=argparse.ArgumentParser(description=__doc__)
    for n in ('source','sdk','database','output'): p.add_argument(n,type=Path)
    a=p.parse_args(); sdk=a.sdk.resolve(); out=a.output.absolute(); base=parent().inherited()
    if os.uname().machine!='aarch64' or out.exists() or out.resolve()!=out or out.is_relative_to(sdk): raise ValueError('fresh external ARM shadow required')
    if sha(a.database)!=base.DATABASE or sha(sdk/'host/usr/lib/llvm-19/bin/clang++')!=base.COMPILER: raise ValueError('pinned native099 toolchain required')
    original={n:(a.source/'Libraries/LibWeb'/n).read_text() for n in list(base.PINS)+[PARSER]}
    changed=transform(original); relative='Libraries/LibWeb/'+PARSER
    rows=[r for r in json.loads(a.database.read_text()) if r['file']==base.OLD+'/native-source/ladybird/'+relative]
    if len(rows)!=1: raise ValueError('unique original parser TU required')
    args=[s.replace(base.OLD,str(sdk)) for s in shlex.split(rows[0]['command'])]
    if args.count('-c')!=1 or args.count('-o')!=1 or [s for s in args if s.startswith('--target=')]!=['--target=aarch64-unknown-aluminos']: raise ValueError('ARM command changed')
    args[args.index('-c')+1]=str(out/'source'/relative); args[args.index('-o')+1]=str(out/'HTMLParser.cpp.o'); args.insert(1,'-I'+str(out/'source/Libraries')); args+=['-MD','-MF',str(out/'HTMLParser.cpp.d')]
    out.mkdir(parents=True)
    for n,t in changed.items():
        path=out/'source/Libraries/LibWeb'/n; path.parent.mkdir(parents=True,exist_ok=True); path.write_text(t)
    env={'PATH':'/usr/bin:/bin','LANG':'C.UTF-8','LD_LIBRARY_PATH':str(sdk/'host/usr/lib/aarch64-linux-gnu')}
    (out/'command.json').write_text(json.dumps({'argv':args,'environment':env,'cwd':str(sdk/'build/aarch64-browser')},indent=2))
    with (out/'compile.log').open('wb') as log: r=subprocess.run(args,cwd=sdk/'build/aarch64-browser',env=env,stdout=log,stderr=subprocess.STDOUT)
    result={'exit':r.returncode,'sources':{n:hashlib.sha256(t.encode()).hexdigest() for n,t in changed.items()},'object_sha256':sha(out/'HTMLParser.cpp.o') if r.returncode==0 else None}
    (out/'result.json').write_text(json.dumps(result,indent=2)); print(json.dumps(result)); raise SystemExit(r.returncode)
if __name__=='__main__': main()
