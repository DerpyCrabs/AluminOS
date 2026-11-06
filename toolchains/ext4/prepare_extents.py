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
    for name in ('ext4_ext_is_unwritten','ext4_ext_get_actual_len','ext4_ext_pblock','ext4_idx_pblock','ext4_ext_store_pblock','ext4_idx_store_pblock','ext4_ext_mark_unwritten'):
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
    start=c.index('static int ext4_ext_grow_indepth(');body=c[start:c.index('\n}\n',start)]
    move=body[body.index('\text_size = sizeof'):body.index('\n\tset_buffer_uptodate')]
    root=body[body.index('\tneh = ext_inode_hdr(inode);'):body.index('\n\terr = ext4_mark_inode_dirty')]
    move=move.replace('sizeof(EXT4_I(inode)->i_data)','60').replace('EXT4_I(inode)->i_data','root').replace('bh->b_data','data').replace('inode->i_sb->s_blocksize','4096').replace('ext_block_hdr(bh)','((struct ext4_extent_header *)data)')
    move=move.replace('ext4_ext_space_block_idx(inode, 0)','((4096-12)/12)').replace('ext4_ext_space_block(inode, 0)','((4096-12)/12)').replace('ext4_extent_block_csum_set(inode, neh)','native_extent_csum(seed, neh)')
    root=root.replace('ext_inode_hdr(inode)','((struct ext4_extent_header *)root)').replace('ext4_ext_space_root_idx(inode, 0)','((60-12)/12)')
    text+='static void native_extent_csum(uint32_t seed, struct ext4_extent_header *h) { size_t offset=12+12*h->eh_max; uint32_t csum=ext4_chksum(seed,h,offset); __builtin_memcpy((char *)h+offset,&csum,4); }\n'
    text+='static void native_grow_root(struct inode *inode,void *root,void *data,ext4_fsblk_t newblock,uint32_t seed) { struct ext4_extent_header *neh; size_t ext_size;\n'+move+'\n'+root+'\n}\n'
    start=c.index('static int ext4_ext_insert_index(');body=c[start:c.index('\n}\n',start)]
    body=body[body.index('\tif (logical >'):body.index('\n\terr = ext4_ext_dirty')]
    text+='static int native_insert_index(struct inode *inode,struct ext4_ext_path *curp,uint32_t logical,ext4_fsblk_t ptr) {struct ext4_extent_idx *ix; int len;\n'+body+'\nreturn 0;\n}\n'
    start=c.index('static int ext4_ext_split(');body=c[start:]
    body=body[body.index('\tneh = ext_block_hdr(bh);'):body.index('\n\t/* move remainder')]
    body=body.replace('ext_block_hdr(bh)','((struct ext4_extent_header *)data)').replace('ext4_ext_space_block(inode, 0)','((4096-12)/12)')
    text+='static void native_init_leaf(void *data) {struct ext4_extent_header *neh; __builtin_memset(data,0,4096);\n'+body+'\n}\n'
    # Import the mutation portion of ext4_ext_rm_leaf. The async owner frees
    # the returned physical range and publishes all affected pages together.
    start=c.index('ext4_ext_rm_leaf(handle_t *handle,');body=c[start:c.index('\n}\n',start)]
    fragment=body[body.index('\t\tif (num == 0)\n'):body.index('\n\t\terr = ext4_ext_dirty')]
    header=(source/'fs/ext4/ext4.h').read_text()
    text+=next(line for line in header.splitlines() if line.startswith('#define EXT_MAX_BLOCKS'))+'\n'
    text+='static void native_trim_extent(struct ext4_extent_header *eh,struct ext4_extent *ex,unsigned num) { unsigned unwritten=ext4_ext_is_unwritten(ex); ext4_lblk_t end=EXT_MAX_BLOCKS-1;\n'+fragment+'\n}\n'
    start=c.index('static int ext4_ext_rm_idx(');body=c[start:c.index('\n}\n',start)]
    fragment=body[body.index('\tif (path[k].p_idx !='):body.index('\n\terr = ext4_ext_dirty')]
    text+='static void native_remove_index(struct ext4_ext_path *path) { int k=0;\n'+fragment+'\n}\n'
    start=c.index('void ext4_ext_tree_init(');body=c[start:c.index('\n}\n',start)]
    fragment=body[body.index('\teh->eh_depth'):body.index('\n\text4_mark_inode_dirty')]
    fragment=fragment.replace('ext4_ext_space_root(inode, 0)','((60-12)/12)')
    text+='static void native_init_root(struct ext4_extent_header *eh) {\n'+fragment+'\n}\n'
    (work/'extent_functions.h').write_text(text)
