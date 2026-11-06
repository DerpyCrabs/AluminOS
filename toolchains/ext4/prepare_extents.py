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
    for name in ('ext4_ext_is_unwritten','ext4_ext_get_actual_len','ext4_ext_pblock','ext4_idx_pblock','ext4_ext_store_pblock','ext4_ext_mark_unwritten'):
        match=re.search(r'static inline [^\n]+\b'+name+r'\(',h)
        start=match.start(); end=h.index('\n}\n',start)+3
        text+=h[start:end]+'\n'
    for name in ('ext4_valid_extent','ext4_valid_extent_idx','ext4_valid_extent_entries','ext4_ext_binsearch_idx','ext4_ext_binsearch'):
        match=re.search(r'static (?:int |void\n)'+name+r'\(',c)
        start=match.start(); end=c.index('\n}\n',start)+3
        text+=c[start:end]+'\n'
    # Pure leaf operations use native-owned staged pages. Tree allocation,
    # journal access and parent-index changes belong to the async owner.
    for name in ('ext4_can_extents_be_merged','ext4_ext_try_to_merge_right'):
        start=c.index('static int '+name+'(');end=c.index('\n}\n',start)+3
        text+=c[start:end]+'\n'
    start=c.index('static void ext4_ext_try_to_merge(');end=c.index('\n}\n',start)+3
    merge=c[start:end].replace('ext4_ext_try_to_merge(handle_t *handle,','native_merge_leaf(')
    merge=merge.replace('\n\text4_ext_try_to_merge_up(handle, inode, path);','')
    text+=merge+'\n'
    start=c.index('ext4_ext_insert_extent(handle_t *handle,')
    body=c[start:c.index('\n}\n',start)]
    begin=body.index('\tex = path[depth].p_ext;')
    stop=body.index('\n\tdepth = ext_depth(inode);',begin)
    append=body[begin:stop].replace('if (ex && !(gb_flags & EXT4_GET_BLOCKS_SPLIT_NOMERGE))','if (ex)')
    begin=body.index('\tnearex = path[depth].p_ext;',body.index('has_space:'))
    insert=body[begin:body.index('\nmerge:',begin)]
    fragments=append+'\n\tif (eh->eh_entries == eh->eh_max) return -EOPNOTSUPP;\n'+insert
    # Remove only journal get-access calls: these buffers have not been
    # published or submitted to I/O. No success-returning kernel shim exists.
    fragments,n=re.subn(r'\t+err = ext4_ext_get_access\(handle, inode,\s+path \+ depth\);\n\t+if \(err\)\n\t+goto errout;','',fragments)
    assert n==3
    text+='static int native_insert_leaf(struct inode *inode, struct ext4_ext_path *path, struct ext4_extent *newext) {\nstruct ext4_extent_header *eh; struct ext4_extent *ex, *nearex; int depth=ext_depth(inode), len, err=0, unwritten;\n'+fragments+'\nmerge:\n native_merge_leaf(inode,path,nearex); return 0;\nerrout: return err;\n}\n'
    (work/'extent_functions.h').write_text(text)
