# SPDX-License-Identifier: GPL-2.0-only
"""Extract pinned upstream functions without rewriting checksum algorithms."""
def prepare(source,work):
    header=(source/'fs/ext4/ext4.h').read_text()
    text=header[:header.index('#ifndef')]
    for name in ('ext4_super_block','ext4_group_desc','ext4_inode'):
        start=header.index('struct '+name+'\n' if name=='ext4_group_desc' else 'struct '+name+' {')
        end=header.index('\n};',start)+3
        text+=header[start:end]+'\n'
    (work/'inode_structs.h').write_text(text)
    sup=(source/'fs/ext4/super.c').read_text()
    start=sup.index('static __le16 ext4_group_desc_csum(')
    end=sup.index('\n}\n',start)+3
    group=sup[start:end]
    start=group.index('\t/* old crc16 code */')
    end=group.index('\nout:',start)
    group=group[:start]+'\t/* Admission rejects non-metadata_csum volumes. */\n\t__builtin_trap();\n'+group[end:]
    inode=(source/'fs/ext4/inode.c').read_text()
    funcs=sup[:sup.index('#include')]+group+'\n'+inode[:inode.index('#include')]
    for name in ('static __u32 ext4_inode_csum(', 'static int ext4_inode_csum_verify(', 'void ext4_inode_csum_set(', 'static int ext4_inode_blocks_set(', 'static blkcnt_t ext4_inode_blocks('):
        start=inode.index(name); end=inode.index('\n}\n',start)+3
        funcs+=inode[start:end]+'\n'
    for name in ('EXT4_EPOCH_BITS','EXT4_EPOCH_MASK','EXT4_NSEC_MASK'):
        funcs+=next(line for line in header.splitlines() if line.startswith('#define '+name))+'\n'
    start=header.index('static inline struct timespec64 ext4_decode_extra_time(');end=header.index('\n}\n',start)+3
    funcs+=header[start:end]+'\n'
    funcs+='static void native_inode_owners(struct ext4_inode *raw_inode,uint32_t *uid,uint32_t *gid) { uint32_t i_uid,i_gid;\n'
    for statement in ('i_uid = (uid_t)le16_to_cpu(raw_inode->i_uid_low);','i_gid = (gid_t)le16_to_cpu(raw_inode->i_gid_low);','i_uid |= le16_to_cpu(raw_inode->i_uid_high) << 16;','i_gid |= le16_to_cpu(raw_inode->i_gid_high) << 16;'):
        assert statement in inode
        funcs+=statement.replace('(uid_t)','(uint32_t)').replace('(gid_t)','(uint32_t)').replace('raw_inode->i_uid_low','raw_inode->i_uid').replace('raw_inode->i_gid_low','raw_inode->i_gid').replace('raw_inode->i_uid_high','raw_inode->osd2.linux2.l_i_uid_high').replace('raw_inode->i_gid_high','raw_inode->osd2.linux2.l_i_gid_high')+'\n'
    funcs+='*uid=i_uid;*gid=i_gid;}\n'
    deletion='raw_inode->i_dtime = cpu_to_le32(ei->i_dtime);'
    assert deletion in inode
    funcs+='static void native_inode_dtime_set(struct ext4_inode *raw_inode,struct ext4_inode_info *ei) { '+deletion+' }\n'
    link_limit=next(line for line in header.splitlines() if line.startswith('#define EXT4_LINK_MAX'))
    statement='raw_inode->i_links_count = cpu_to_le16(inode->i_nlink);'
    assert statement in inode
    funcs+=link_limit+'\nstatic void native_inode_links_set(struct ext4_inode *raw_inode,struct inode *inode) { '+statement+' }\n'
    mode_store='raw_inode->i_mode = cpu_to_le16(inode->i_mode);'
    assert mode_store in inode
    funcs+='static void native_inode_mode_set(struct ext4_inode *raw_inode,uint16_t mode) { '+mode_store.replace('cpu_to_le16(inode->i_mode)','cpu_to_le16(mode)')+' }\n'
    # Field serialization from ext4_do_update_inode, with native scalar inputs.
    stores=[
        ('raw_inode->i_mode = cpu_to_le16(inode->i_mode);','inode->i_mode','mode'),
        ('raw_inode->i_uid_low = cpu_to_le16(low_16_bits(i_uid));','low_16_bits(i_uid)','(uid & 65535)'),
        ('raw_inode->i_gid_low = cpu_to_le16(low_16_bits(i_gid));','low_16_bits(i_gid)','(gid & 65535)'),
        ('raw_inode->i_uid_high =\n\t\t\t\tcpu_to_le16(high_16_bits(i_uid));','high_16_bits(i_uid)','(uid >> 16)'),
        ('raw_inode->i_gid_high =\n\t\t\t\tcpu_to_le16(high_16_bits(i_gid));','high_16_bits(i_gid)','(gid >> 16)'),
        ('raw_inode->i_generation = cpu_to_le32(inode->i_generation);','inode->i_generation','generation')]
    funcs+='static void native_inode_identity(struct ext4_inode *raw_inode,uint16_t mode,uint32_t uid,uint32_t gid,uint32_t generation) {\n'
    for statement,old,new in stores:
        assert statement in inode
        left,equals,right=statement.partition('=')
        funcs+=(left+equals+right.replace(old,new)).replace('raw_inode->i_uid_low','raw_inode->i_uid').replace('raw_inode->i_gid_low','raw_inode->i_gid').replace('raw_inode->i_uid_high','raw_inode->osd2.linux2.l_i_uid_high').replace('raw_inode->i_gid_high','raw_inode->osd2.linux2.l_i_gid_high')+'\n'
    funcs+='}\n'
    namei=(source/'fs/ext4/namei.c').read_text()
    statement='memcpy(kaddr, disk_link->name, disk_link->len);'
    assert statement in namei
    funcs+=namei[:namei.index('#include')]
    funcs+='static void native_symlink_copy(void *kaddr,const void *name,size_t len) { '+statement.replace('memcpy','__builtin_memcpy').replace('disk_link->name','name').replace('disk_link->len','len')+' }\n'
    bitmap=(source/'fs/ext4/bitmap.c').read_text()
    start=bitmap.index('int ext4_inode_bitmap_csum_verify('); end=bitmap.index('\n}\n',start)+3
    funcs+=bitmap[:bitmap.index('#include')]+bitmap[start:end]+'\n'
    balloc=(source/'fs/ext4/balloc.c').read_text()
    funcs+=balloc[:balloc.index('#include')]
    for name in ('static inline int test_root(', 'int ext4_bg_has_super('):
        start=balloc.index(name); end=balloc.index('\n}\n',start)+3
        funcs+=balloc[start:end]+'\n'
    for name in ('int ext4_block_bitmap_csum_verify(', 'void ext4_block_bitmap_csum_set(', 'void ext4_inode_bitmap_csum_set('):
        start=bitmap.index(name);end=bitmap.index('\n}\n',start)+3
        funcs+=bitmap[start:end]+'\n'
    for name in ('__u32 ext4_free_group_clusters(', 'void ext4_free_group_clusters_set(', 'void ext4_group_desc_csum_set(', '__u32 ext4_free_inodes_count(', 'void ext4_free_inodes_set(', '__u32 ext4_itable_unused_count(', 'void ext4_itable_unused_set(', '__u32 ext4_used_dirs_count(', 'void ext4_used_dirs_set('):
        start=sup.index(name);end=sup.index('\n}\n',start)+3
        funcs+=sup[start:end]+'\n'
    start=header.index('static inline void ext4_free_blocks_count_set(');end=header.index('\n}\n',start)+3
    funcs+=header[start:end]+'\n'
    mb=(source/'fs/ext4/mballoc.c').read_text()
    funcs+=mb[:mb.index('#include')]
    for name in ('static void mb_clear_bits(', 'void mb_set_bits('):
        start=mb.index(name);end=mb.index('\n}\n',start)+3
        funcs+=mb[start:end]+'\n'
    # The disk mutation portion of ext4_mb_mark_context. Native transactions
    # own staged buffers; no Linux locks, buffer cache or implicit I/O wrappers.
    start=mb.index('\tif (state) {',mb.index('ext4_mb_mark_context('))
    end=mb.index('\n\text4_unlock_group',start)
    fragment=mb[start:end].replace('bitmap_bh->b_data','bitmap')
    funcs+='static void native_mark_bitmap(struct super_block *sb, struct ext4_group_desc *gdp, struct buffer_head *bitmap_bh, void *bitmap, ext4_group_t group, unsigned blkoff, unsigned len, unsigned changed, int state) {\n'+fragment+'\n}\n'
    start=header.index('static inline void ext4_isize_set(');end=header.index('\n}\n',start)+3
    funcs+=header[start:end]+'\n'
    ialloc=(source/'fs/ext4/ialloc.c').read_text()
    start=ialloc.index('\tcount = ext4_free_inodes_count(sb, gdp) + 1;',ialloc.index('void ext4_free_inode('))
    end=ialloc.index('\n\tif (is_directory)',start)
    # The caller validates a regular, fully reclaimed inode. Private bitmap
    # storage has exclusive ownership; journal publication belongs to Rust.
    funcs+=ialloc[:ialloc.index('#include')]
    funcs+='static void native_free_inode_count(struct super_block *sb,struct ext4_group_desc *gdp) { unsigned count;\n'+ialloc[start:end]+'\n}\n'
    allocation='ext4_free_inodes_set(sb, gdp, ext4_free_inodes_count(sb, gdp) - 1);'
    assert allocation in ialloc
    start=ialloc.index('\t\tif (ino > free)',ialloc.index('/* Update the relevant bg descriptor fields */'))
    end=ialloc.index('\n\t\tif (!(sbi->s_mount_state',start)
    funcs+='static void native_allocate_inode_count(struct super_block *sb,struct ext4_group_desc *gdp,unsigned ino) { unsigned free=EXT4_INODES_PER_GROUP(sb)-ext4_itable_unused_count(sb,gdp);\n'+ialloc[start:end]+'\n'+allocation+'\n}\n'
    directory_count='ext4_used_dirs_set(sb, gdp, ext4_used_dirs_count(sb, gdp) + 1);'
    assert directory_count in ialloc
    funcs+='static void native_allocate_directory_count(struct super_block *sb,struct ext4_group_desc *gdp) { '+directory_count+' }\n'
    statement='count = ext4_used_dirs_count(sb, gdp) - 1;'
    assert statement in ialloc
    funcs+='static void native_free_directory_count(struct super_block *sb,struct ext4_group_desc *gdp) { unsigned count; '+statement+' ext4_used_dirs_set(sb,gdp,count); }\n'
    orphan=(source/'fs/ext4/orphan.c').read_text()
    funcs+=orphan[:orphan.index('#include')]
    statements=['NEXT_ORPHAN(inode) = le32_to_cpu(sbi->s_es->s_last_orphan);',
                'sbi->s_es->s_last_orphan = cpu_to_le32(inode->i_ino);',
                'sbi->s_es->s_last_orphan = cpu_to_le32(ino_next);',
                'NEXT_ORPHAN(i_prev) = ino_next;', 'NEXT_ORPHAN(inode) = 0;']
    for statement in statements:assert statement in orphan
    def adapted(statement):
        return statement.replace('NEXT_ORPHAN(inode)','ei->i_dtime').replace('NEXT_ORPHAN(i_prev)','previous->i_dtime').replace('inode->i_ino','number')
    funcs+='static void native_orphan_add(struct ext4_sb_info *sbi,struct ext4_inode_info *ei,uint32_t number) { '+adapted(statements[0])+adapted(statements[1])+' }\n'
    funcs+='static void native_orphan_remove(struct ext4_sb_info *sbi,struct ext4_inode_info *ei,struct ext4_inode_info *previous,uint32_t ino_next) { if(previous) { '+adapted(statements[3])+' } else { '+adapted(statements[2])+' } '+adapted(statements[4])+' }\n'
    (work/'inode_functions.h').write_text(funcs)
