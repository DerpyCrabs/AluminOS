# SPDX-License-Identifier: GPL-2.0-only
import re

def prepare(source,work):
    h=(source/'fs/ext4/ext4_extents.h').read_text()
    c=(source/'fs/ext4/extents.c').read_text()
    text=h[:h.index('#ifndef')]
    for name in ('ext4_extent_tail','ext4_extent','ext4_extent_idx','ext4_extent_header','ext4_ext_path'):
        start=h.index('struct '+name+' {'); end=h.index('\n};',start)+3
        text+=h[start:end]+'\n'
    text+='''
#define EXT_INIT_MAX_LEN (1U << 15)
#define EXT_FIRST_EXTENT(h) ((struct ext4_extent *)((char *)(h)+12))
#define EXT_FIRST_INDEX(h) ((struct ext4_extent_idx *)((char *)(h)+12))
#define EXT_LAST_EXTENT(h) (EXT_FIRST_EXTENT(h)+(h)->eh_entries-1)
#define EXT_LAST_INDEX(h) (EXT_FIRST_INDEX(h)+(h)->eh_entries-1)
#define ext_debug(inode,...) ((void)(inode))
'''
    for name in ('ext4_ext_is_unwritten','ext4_ext_get_actual_len','ext4_ext_pblock','ext4_idx_pblock'):
        match=re.search(r'static inline [^\n]+\b'+name+r'\(',h)
        start=match.start(); end=h.index('\n}\n',start)+3
        text+=h[start:end]+'\n'
    for name in ('ext4_valid_extent','ext4_valid_extent_idx','ext4_valid_extent_entries','ext4_ext_binsearch_idx','ext4_ext_binsearch'):
        match=re.search(r'static (?:int |void\n)'+name+r'\(',c)
        start=match.start(); end=c.index('\n}\n',start)+3
        text+=c[start:end]+'\n'
    (work/'extent_functions.h').write_text(text)
