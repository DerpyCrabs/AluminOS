"""Compile module export validation with one index of local binding names."""
import json
from pathlib import Path
import shlex
import subprocess
from compile_inputs import authenticate, target, sha

SOURCE = '0d39a4d755eac4460fc918035c402657d0fe079986425ba13d1ac20ed7d94183'


def patch(text):
    begin = text.index('void Parser::parse_module(')
    finish = text.index('\nNonnullRefPtr<Declaration const> Parser::parse_declaration()', begin)
    prefix, suffix = text[:begin], text[finish:]
    text = text[begin:finish]
    start = text.index('            bool found = false;')
    end = text.index('\n            if (!found)', start)
    original = text[start:end]
    if original.count('for_each_lexically_declared_identifier') != 1 or original.count('for_each_var_declared_identifier') != 1 or original.count('has_bound_name') != 1:
        raise ValueError('module export validation changed')
    text = text[:start] + '            bool found = declared_names.contains(exported_name.value());\n' + text[end:]
    anchor = '    for (auto& export_statement : program.exports()) {'
    if text.count(anchor) != 1:
        raise ValueError('unique export loop required')
    text = text.replace(anchor, """    // Index bindings once. Export validation must not rescan the whole AST
    // for each name in a bundled module's export list.
    HashTable<Utf16FlyString> declared_names;
    if (!program.exports().is_empty()) {
        MUST(program.for_each_lexically_declared_identifier([&](auto const& identifier) {
            declared_names.set(identifier.string());
        }));
        MUST(program.for_each_var_declared_identifier([&](auto const& identifier) {
            declared_names.set(identifier.string());
        }));
        for (auto const& import : program.imports()) {
            for (auto const& entry : import->entries())
                declared_names.set(entry.local_name);
        }
    }

""" + anchor)
    return prefix.replace('#include <AK/Array.h>', '#include <AK/Array.h>\n#include <AK/HashTable.h>') + text + suffix


def compile_module(database, output, arch, environment):
    rows = [row for row in json.loads(Path(database).read_text())
            if row['file'].endswith('/LibJS/Parser.cpp')]
    if len(rows) != 1:
        raise ValueError('one module compile command required')
    row = rows[0]
    flags = shlex.split(row['command'])
    target(flags, arch)
    authenticate(flags)
    source = Path(row['file'])
    if sha(source) != SOURCE:
        raise ValueError('module SDK source changed')
    generated = Path(output)/'Parser.cpp'
    generated.write_text(patch(source.read_text()))
    obj = Path(output)/'Parser.o'
    flags[flags.index('-c')+1] = str(generated)
    flags[flags.index('-o')+1] = str(obj)
    command = ['ccache', *flags]
    (Path(output)/'Parser-command.json').write_text(json.dumps(command, indent=2)+'\n')
    subprocess.run(command, cwd=row['directory'], env=environment, check=True)
    return dict(source=sha(source), recipe=sha(__file__), generated=sha(generated), object=sha(obj))
