"""Bound the engine's standard, partitioned HTTP memory cache."""
import json
from pathlib import Path
import shlex
import subprocess
from compile_inputs import authenticate, target, sha
SOURCES = {
    'MemoryCache': ('/LibHTTP/Cache/MemoryCache.cpp', 'e401e41e2976b86c4e91c78fda699f6a077364b90436ca21ae1cffb0fe5b5af4'),
    'Fetching': ('/LibWeb/Fetch/Fetching/Fetching.cpp', 'f386e211444b96a872dc4cb88f00d39a489d2bac9501062cbedb112acf640618'),
}

def patch_cache(text):
    text = '#include "CacheBudget.h"\n'+text
    anchor = '    m_pending_entries.ensure(cache_key).append(move(cache_entry));'
    assert text.count(anchor) == 1
    text = text.replace(anchor, '    AluminOSShell::trim_http_cache(m_pending_entries, 0, 63);\n'+anchor)
    anchor = '        m_complete_entries.ensure(cache_key).append(move(cache_entry));'
    assert text.count(anchor) == 1
    return text.replace(anchor, '''        constexpr size_t byte_limit = 16 * 1024 * 1024;
        if (cache_entry.response_body.size() > byte_limit)
            return;
        // A newer response replaces this representation, rather than leaving
        // a stale first match and accumulating copies on every refresh.
        if (auto previous = m_complete_entries.get(cache_key); previous.has_value()) {
            previous->remove_all_matching([&](auto const& entry) { return entry.vary_key == vary_key; });
            if (previous->is_empty()) m_complete_entries.remove(cache_key);
        }
        AluminOSShell::trim_http_cache(m_complete_entries, byte_limit - cache_entry.response_body.size(), 127);
'''+anchor)

def patch_fetching(text):
    anchor = '        return *m_cache.ensure(key, [] {'
    assert text.count(anchor) == 1
    text = text.replace(anchor, '''        if (auto index = m_recency.find_first_index(key); index.has_value())
            m_recency.remove(*index);
        else if (m_recency.size() == 16) {
            m_cache.remove(m_recency[0]);
            m_recency.remove(0);
        }
        m_recency.append(key);
'''+anchor)
    text = text.replace('        m_cache.clear();', '        m_cache.clear();\n        m_recency.clear();')
    anchor = '    HashMap<Infrastructure::NetworkPartitionKey, NonnullRefPtr<HTTP::MemoryCache>> m_cache;'
    assert text.count(anchor) == 1
    return text.replace(anchor, anchor+'\n    Vector<Infrastructure::NetworkPartitionKey> m_recency;')

def compile_cache(database, output, arch, environment):
    rows = json.loads(Path(database).read_text())
    records = {}
    for name, (suffix, digest) in SOURCES.items():
        matches = [row for row in rows if row['file'].endswith(suffix)]
        if len(matches) != 1: raise ValueError('one HTTP cache compile command required: '+name)
        row = matches[0]; source = Path(row['file'])
        if sha(source) != digest: raise ValueError('HTTP cache SDK source changed')
        flags = shlex.split(row['command']); target(flags, arch); authenticate(flags)
        generated = Path(output)/(name+'.cpp'); obj = Path(output)/(name+'.o')
        generated.write_text((patch_cache if name == 'MemoryCache' else patch_fetching)(source.read_text()))
        flags.insert(1, '-I'+str(Path(__file__).resolve().parent))
        flags[flags.index('-c')+1] = str(generated); flags[flags.index('-o')+1] = str(obj)
        command = ['ccache', *flags]
        (Path(output)/(name+'-command.json')).write_text(json.dumps(command, indent=2)+'\n')
        subprocess.run(command, cwd=row['directory'], env=environment, check=True)
        records[name] = dict(source=digest, generated=sha(generated), object=sha(obj))
    return dict(sources=records, recipe=sha(__file__), budget=sha(Path(__file__).with_name('CacheBudget.h')))
