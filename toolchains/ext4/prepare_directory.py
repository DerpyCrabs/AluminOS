# SPDX-License-Identifier: GPL-2.0-only
import re

def prepare(source, work):
    h=(source/'fs/ext4/ext4.h').read_text()
    d=(source/'fs/ext4/dir.c').read_text()
    n=(source/'fs/ext4/namei.c').read_text()
    text=h[:h.index('#ifndef')]
    for name in ('ext4_dir_entry_2','ext4_dir_entry_hash','ext4_dir_entry_tail'):
        start=h.index('struct '+name+' {');end=h.index('\n};',start)+3
        text+=h[start:end]+'\n'
    for name in ('ext4_hash_in_dirent','ext4_dir_rec_len','ext4_rec_len_from_disk','ext4_rec_len_to_disk'):
        m=re.search(r'static inline [^{};]+\b'+name+r'\(',h)
        end=h.index('\n}\n',m.start())+3;text+=h[m.start():end]+'\n'
    for unit,names in ((d,('is_fake_dir_entry','__ext4_check_dir_entry')),(n,('ext4_initialize_dirent_tail','get_dirent_tail','ext4_dirblock_csum','ext4_dirblock_csum_verify','ext4_dirblock_csum_set'))):
        text+=unit[:unit.index('#include')]
        for name in names:
            m=re.search(r'^(?:static )?(?:struct [^\n]+|bool|int|void|__le32)\s+\*?\s*'+name+r'\(',unit,re.M)
            if not m:raise ValueError(name)
            end=unit.index('\n}\n',m.start())+3;text+=unit[m.start():end]+'\n'
    start=h.index('#define S_SHIFT 12')
    end=h.index('\n}\n',h.index('static inline void ext4_set_de_type',start))+3
    text+=h[start:end]+'\n'
    start=n.index('static inline struct ext4_dir_entry_2 *\next4_next_entry(')
    text+=n[start:n.index('\n}\n',start)+3]+'\n'
    for name in ('ext4_find_dest_de','ext4_insert_dentry','ext4_generic_delete_entry'):
        m=re.search(r'^(?:int|void) '+name+r'\(',n,re.M)
        body=n[m.start():n.index('\n}\n',m.start())+3]
        if name=='ext4_find_dest_de':
            # The boundary validates the entire block and rejects duplicate
            # names before selecting space; encrypted/casefolded names fail closed.
            check='\t\tif (ext4_match(dir, fname, de))\n\t\t\treturn -EEXIST;\n'
            assert check in body;body=body.replace(check,'')
        if name=='ext4_generic_delete_entry':
            # This is a private dirent mutation, not inode publication. Native
            # transaction ownership must update parent metadata with the block.
            check='\t\t\tinode_inc_iversion(dir);\n'
            assert check in body;body=body.replace(check,'')
        text+=body+'\n'
    # Keep Linux's block serialization, excluding inline-directory conversion
    # (not admitted) and buffer-cache/journal publication (native owner).
    start=n.index('int ext4_init_dirblock(')
    body=n[start:n.index('\n}\n',start)+3]
    body=body[body.index('{')+1:body.index('\n\tBUFFER_TRACE')]
    body=body.replace('bh->b_size','inode->i_sb->s_blocksize')
    body=body.replace('csum_size = 0, header_size','csum_size = 0')
    first=body.index('\tif (inline_buf) {');last=body.index('\n\t} else {',first)
    end=body.index('\n\t}',last+1)
    body=body[:first]+body[last+len('\n\t} else {'):end]+body[end+len('\n\t}'):]
    text+='static void native_init_dirblock(struct inode *inode, struct buffer_head *bh, unsigned int parent_ino)\n{'+body+'\n}\n'
    start=n.index('\tde = (struct ext4_dir_entry_2 *) bh->b_data;',n.index('add_to_new_block:'))
    end=n.index('\n\tretval = add_dirent_to_buf',start)
    fragment=n[start:end]
    text+='static void native_empty_dirblock(struct buffer_head *bh) { struct ext4_dir_entry_2 *de; unsigned blocksize=4096, csum_size=sizeof(struct ext4_dir_entry_tail);\n'+fragment+'\n}\n'
    start=n.index('bool ext4_empty_dir(')
    part=n[start:n.index('static int ext4_rmdir(',start)]
    first=part.index('\tif (ext4_check_dir_entry(')
    first_end=part.index(') {',first)+1
    second=part.index('\tif (ext4_check_dir_entry(',first_end)
    second_end=part.index(') {',second)+1
    a=part[first:first_end].replace('bh->b_size','4096')
    b=part[second:second_end].replace('bh->b_size','4096')
    text+='static int native_empty_header(struct inode *inode,struct buffer_head *bh) { struct super_block *sb=inode->i_sb; struct ext4_dir_entry_2 *de=(void *)bh->b_data; unsigned offset;\n'+a+' return -EINVAL;\n offset=ext4_rec_len_from_disk(de->rec_len,sb->s_blocksize); de=ext4_next_entry(de,sb->s_blocksize);\n'+b+' return -EINVAL;\n return offset+ext4_rec_len_from_disk(de->rec_len,sb->s_blocksize);\n}\n'
    statement='ent->parent_de->inode = cpu_to_le32(dir_ino);'
    assert statement in n
    text+='static void native_reparent(struct ext4_dir_entry_2 *de,unsigned dir_ino) { '+statement.replace('ent->parent_de','de')+' }\n'
    (work/'directory_functions.h').write_text(text)
