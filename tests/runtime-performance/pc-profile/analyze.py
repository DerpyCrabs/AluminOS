#!/usr/bin/env python3
"""Resolve flat perf report -D samples against exact nm -n -S -C output."""
import argparse
import bisect
import collections
import hashlib
import json
import re
from pathlib import Path

SAMPLE = re.compile(r'^(?:(\d+)\s+)?(\d+)\s+0x[0-9a-f]+\s+\[0x[0-9a-f]+\]: PERF_RECORD_SAMPLE\(IP,\s*(0x[0-9a-f]+)\):\s*(\d+)/(\d+):\s*(0x[0-9a-f]+)\s+period:\s*(\d+)\s+addr:\s*(?:0x[0-9a-f]+|\d+)\s*$', re.I)
NM = re.compile(r'^([0-9a-f]+)\s+(?:([0-9a-f]+)\s+)?([TtWw])\s+(.+)$', re.I)

def lines(path):
    with path.open() as stream:
        yield from stream

def symbols(path):
    groups = collections.defaultdict(list)
    for line in path.read_text().splitlines():
        m = NM.match(line)
        if m:
            address, size, kind, name = m.groups()
            groups[int(address, 16)].append((int(size, 16) if size else 0, kind, name))
    ranges = []
    for start, rows in sorted(groups.items()):
        # Zero-size labels do not imply a range extending to the next symbol.
        size = max(s for s, _, _ in rows)
        if not size: continue
        aliases = sorted(set(n for _, _, n in rows))
        sized = sorted((n for s, _, n in rows if s), key=lambda n: (n.startswith('__'), len(n), n))
        ranges.append((start, start + size, sized[0], aliases))
    # Reject overlapping distinct ranges rather than silently picking a symbol.
    for a, b in zip(ranges, ranges[1:]):
        if a[1] > b[0]: raise ValueError(f'overlapping symbol ranges: {a[2]} / {b[2]}')
    return ranges

def classify(aliases):
    # Explicit prefixes only; unrecognized runtime/third-party routines remain other.
    if 'aluminos_kernel::browser_guest::profile_idle_wait' in aliases: return 'OS/idle'
    # Private names are taken from the pinned rpmalloc translation unit's nm output.
    rpmalloc_private = {'block_deallocate', 'get_thread_heap_allocate', 'heap_allocate_block_aligned', 'heap_allocate_block_generic', 'heap_allocate_block_huge', 'heap_allocate_block_small_to_large', 'heap_free_all', 'heap_get_page_generic', 'heap_get_span', 'heap_make_free_page_available', 'heap_reallocate_block', 'huge_cache_push', 'page_adopt_thread_free_block_list', 'page_available_to_free', 'page_initialize_blocks', 'page_put_thread_free_block', 'span_allocate_page', 'span_deallocate_block'}
    if any(n.startswith('aluminos_je_') for n in aliases): return 'libc/jemalloc'
    if any(n in rpmalloc_private or n.startswith(('rpmalloc', 'rpaligned_', 'rpfree', 'rpcalloc', 'rprealloc', 'rpzalloc', 'rpmemalign', 'rpposix_memalign', 'aluminos_rpmalloc_')) for n in aliases): return 'libc/rpmalloc'
    if any(n.startswith(('mi_', '_mi_', 'aluminos_mimalloc_')) for n in aliases): return 'libc/mimalloc'
    if any(n.startswith(('frg::', 'mlibc::', '__mlibc_', '__frg_')) for n in aliases): return 'libc/frg'
    libc = {'malloc','free','realloc','calloc','aligned_alloc','posix_memalign','strlen','strnlen','strcmp','strncmp','strchr','strrchr','memchr','memcmp','memcpy','memmove','memset','pthread_mutex_lock','pthread_mutex_unlock'}
    if any(n in libc or n.startswith(('libc_string_profile::', 'os_runtime_profile::', 'aluminos_arm_copy_', 'aluminos_arm_move_', 'aluminos_arm_fill_', 'aluminos_arm_compare_')) for n in aliases): return 'libc/frg'
    if any(n.startswith(('Sk', 'skia::', 'skvx::', 'skcms_', 'sksl::', 'SkSL::')) or (n.startswith(('neon::', 'portable::')) and 'SkRasterPipelineStage*' in n) for n in aliases): return 'raster'
    if any(n.startswith(('JS::', 'Web::', 'AK::', 'GC::', 'Core::', 'Gfx::')) for n in aliases): return 'engine'
    if any(n.startswith(('aluminos::', 'aluminos_', 'core::', 'alloc::', 'compiler_builtins::', '<aluminos', '<core::', '<alloc::')) for n in aliases): return 'OS/Rust'
    return 'other'

def analyze(raw, nm, pid=None, tid=None, misc=4, start=None, end=None, slide=0):
    ranges = symbols(nm); starts = [r[0] for r in ranges]
    totals = collections.Counter(); by_symbol = {}; classes = collections.defaultdict(collections.Counter)
    first = last = None; unknown = collections.Counter(); contexts = collections.Counter(); cpus = collections.Counter()
    for line in lines(raw):
        if 'PERF_RECORD_SAMPLE(' not in line: continue
        m = SAMPLE.match(line)
        if not m: raise ValueError('unrecognized sample line: '+line.strip())
        cpu = int(m.group(1)) if m.group(1) is not None else None
        stamp, mode, p, t, ip, period = (int(v, 16) if v.startswith('0x') else int(v) for v in m.groups()[1:])
        contexts[mode & 7] += 1
        if (pid is not None and p != pid) or (tid is not None and t != tid) or (mode & 7) != misc: continue
        if (start is not None and stamp < start) or (end is not None and stamp >= end): continue
        cpus[str(cpu) if cpu is not None else 'unrecorded'] += 1
        first = stamp if first is None else min(first, stamp); last = stamp if last is None else max(last, stamp)
        totals['samples'] += 1; totals['period'] += period
        if period == 1: totals['period_one_samples'] += 1
        address = ip - slide; i = bisect.bisect_right(starts, address)-1
        row = ranges[i] if i >= 0 and address < ranges[i][1] else None
        if row:
            lo, hi, name, aliases = row; key = hex(lo)
            if key not in by_symbol: by_symbol[key] = dict(address=key, end=hex(hi), symbol=name, aliases=aliases, category=classify(aliases), samples=0, period=0)
            item = by_symbol[key]; item['samples'] += 1; item['period'] += period
            category = item['category']
        else:
            totals['unknown_samples'] += 1; totals['unknown_period'] += period; unknown[hex(ip)] += 1; category = 'unknown'
        classes[category]['samples'] += 1; classes[category]['period'] += period
    for item in by_symbol.values():
        item['sample_pct'] = 100*item['samples']/totals['samples'] if totals['samples'] else 0
        item['period_pct'] = 100*item['period']/totals['period'] if totals['period'] else 0
    return dict(inputs={str(p): hashlib.sha256(p.read_bytes()).hexdigest() for p in (raw,nm)}, filters=dict(pid=pid,tid=tid,misc=misc,start_ns=start,end_ns=end,slide=slide), first_ns=first,last_ns=last, totals=dict(totals), cpus=dict(cpus), unknown_sample_pct=100*totals['unknown_samples']/totals['samples'] if totals['samples'] else 0, unknown_period_pct=100*totals['unknown_period']/totals['period'] if totals['period'] else 0, all_context_counts=dict(contexts), classes=dict(classes), symbols=sorted(by_symbol.values(),key=lambda r:r['period'],reverse=True), unknown_ips=unknown.most_common(30))

def main():
    p=argparse.ArgumentParser(description=__doc__); p.add_argument('raw',type=Path); p.add_argument('nm',type=Path); p.add_argument('--output',type=Path)
    for key in ('pid','tid','misc','start','end','slide'): p.add_argument('--'+key,type=lambda v:int(v,0),default=4 if key=='misc' else 0 if key=='slide' else None)
    a=p.parse_args(); result=analyze(a.raw,a.nm,a.pid,a.tid,a.misc,a.start,a.end,a.slide); text=json.dumps(result,indent=2)+'\n'
    if a.output: a.output.write_text(text)
    else: print(text,end='')
if __name__=='__main__': main()
