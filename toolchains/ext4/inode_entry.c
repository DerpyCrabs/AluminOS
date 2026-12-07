/* SPDX-License-Identifier: GPL-2.0-only */
#include "inode_adapter.h"
#pragma GCC diagnostic push
#pragma GCC diagnostic ignored "-Wsign-compare"
#include "inode_functions.h"
#pragma GCC diagnostic pop
int aluminos_ext4_probe(const void *, size_t, uint64_t, uint64_t *);
static int context(const void *super, size_t length, uint64_t capacity,
                   struct ext4_super_block *es, struct super_block *sb,
                   struct ext4_sb_info *sbi, uint64_t *blocks) {
    int error = aluminos_ext4_probe(super,length,capacity,blocks);
    if (error) return error;
    __builtin_memcpy(es,super,1024);
    if (es->s_creator_os != EXT4_OS_LINUX) return -EOPNOTSUPP;
    *sbi = (struct ext4_sb_info){sb,es,ext4_chksum(~0U,es->s_uuid,16),64,256};
    sb->native=sbi;
    return 0;
}
int aluminos_ext4_group(const void *super, size_t slen, uint64_t capacity,
                       uint32_t group, const void *data, size_t len, uint64_t *table) {
    if (!data || !table || len!=64) return -EINVAL;
    struct ext4_super_block es; struct super_block sb; struct ext4_sb_info sbi;
    uint64_t blocks;
    int error=context(super,slen,capacity,&es,&sb,&sbi,&blocks);
    if (error) return error;
    uint64_t groups=(blocks+es.s_blocks_per_group-1)/es.s_blocks_per_group;
    if (group>=groups) return -EINVAL;
    struct ext4_group_desc gd; __builtin_memcpy(&gd,data,64);
    if (gd.bg_checksum!=ext4_group_desc_csum(&sb,group,&gd)) return -EINVAL;
    uint64_t t=gd.bg_inode_table_lo|((uint64_t)gd.bg_inode_table_hi<<32);
    uint64_t b=gd.bg_block_bitmap_lo|((uint64_t)gd.bg_block_bitmap_hi<<32);
    uint64_t i=gd.bg_inode_bitmap_lo|((uint64_t)gd.bg_inode_bitmap_hi<<32);
    uint64_t count=es.s_inodes_per_group/16;
    if (!t || !b || !i || t>=blocks || b>=blocks || i>=blocks || count>blocks-t
        || b==i || (b>=t && b<t+count) || (i>=t && i<t+count)) return -EINVAL;
    *table=t;
    return 0;
}
int aluminos_ext4_inode(const void *super, size_t slen, uint64_t capacity,
                       uint32_t number, const void *data, size_t len) {
    if (!data || len!=256) return -EINVAL;
    struct ext4_super_block es; struct super_block sb; struct ext4_sb_info sbi;
    uint64_t blocks;
    int error=context(super,slen,capacity,&es,&sb,&sbi,&blocks);
    if (error) return error;
    if (!number || number>es.s_inodes_count) return -EINVAL;
    union { struct ext4_inode raw; unsigned char bytes[256]; } storage;
    __builtin_memcpy(storage.bytes,data,256);
    struct ext4_inode *raw=&storage.raw;
    if (raw->i_extra_isize>128 || raw->i_extra_isize%4) return -EINVAL;
    struct inode inode={.i_sb=&sb};
    struct ext4_inode_info ei={.i_csum_seed=ext4_chksum(sbi.s_csum_seed,&number,4),.i_extra_isize=raw->i_extra_isize};
    ei.i_csum_seed=ext4_chksum(ei.i_csum_seed,&raw->i_generation,4);
    return ext4_inode_csum_verify(&inode,raw,&ei) ? 0 : -EINVAL;
}
/* Native owner helpers: offsets come from admitted upstream disk structures. */
int aluminos_ext4_inode_location(const void *super,size_t slen,uint64_t capacity,
                                uint32_t number,uint64_t output[3]) {
    if (!output) return -EINVAL;
    struct ext4_super_block es; struct super_block sb; struct ext4_sb_info sbi;
    uint64_t blocks;
    int error=context(super,slen,capacity,&es,&sb,&sbi,&blocks);
    if (error) return error;
    if (!number || number>es.s_inodes_count) return -EINVAL;
    uint32_t group=(number-1)/es.s_inodes_per_group;
    uint64_t block=1+group/64;
    if (block>=blocks) return -EINVAL;
    output[0]=group; output[1]=block; output[2]=(number-1)%es.s_inodes_per_group;
    return 0;
}
int aluminos_ext4_inode_group(const void *super,size_t slen,uint64_t capacity,
                             uint32_t number,const void *descriptor,uint64_t output[2]) {
    if (!descriptor || !output) return -EINVAL;
    uint64_t location[3],table;
    int error=aluminos_ext4_inode_location(super,slen,capacity,number,location);
    if (error) return error;
    error=aluminos_ext4_group(super,slen,capacity,location[0],descriptor,64,&table);
    if (error) return error;
    struct ext4_group_desc gd; __builtin_memcpy(&gd,descriptor,64);
    if (gd.bg_flags&1) return -2; /* INODE_UNINIT: no allocated inode bitmap */
    output[0]=table+location[2]/16;
    output[1]=gd.bg_inode_bitmap_lo|((uint64_t)gd.bg_inode_bitmap_hi<<32);
    return 0;
}
int aluminos_ext4_inode_allocated(const void *super,size_t slen,uint64_t capacity,
                                 uint32_t number,const void *descriptor,
                                 const void *bitmap,size_t length) {
    if (!bitmap || length!=4096) return -EINVAL;
    uint64_t location[2];
    int error=aluminos_ext4_inode_group(super,slen,capacity,number,descriptor,location);
    if (error) return error;
    struct ext4_super_block es; struct super_block sb; struct ext4_sb_info sbi;
    uint64_t blocks;
    error=context(super,slen,capacity,&es,&sb,&sbi,&blocks);
    if (error) return error;
    struct ext4_group_desc gd; __builtin_memcpy(&gd,descriptor,64);
    struct buffer_head bh={bitmap};
    if (!ext4_inode_bitmap_csum_verify(&sb,&gd,&bh)) return -EINVAL;
    unsigned bit=(number-1)%es.s_inodes_per_group;
    return (((const unsigned char *)bitmap)[bit/8]&(1U<<(bit%8))) ? 0 : -2;
}
/* Journal bootstrap only: a committed checkpoint can update the descriptor
 * checksum before its inode bitmap home page. The journal inode is permanently
 * reserved, so verify its bit here and defer the full bitmap checksum until
 * replay finishes. Ordinary file admission never uses this entry point. */
int aluminos_ext4_journal_inode_allocated(const void *super,size_t slen,uint64_t capacity,
                                         uint32_t number,const void *descriptor,
                                         const void *bitmap,size_t length) {
    if(!bitmap||length!=4096)return -EINVAL;
    struct ext4_super_block es;struct super_block sb;struct ext4_sb_info sbi;uint64_t blocks;
    int error=context(super,slen,capacity,&es,&sb,&sbi,&blocks);if(error)return error;
    if(number!=es.s_journal_inum)return -EINVAL;
    uint64_t location[2];error=aluminos_ext4_inode_group(super,slen,capacity,number,descriptor,location);if(error)return error;
    unsigned bit=(number-1)%es.s_inodes_per_group;
    return (((const unsigned char *)bitmap)[bit/8]&(1U<<(bit%8)))?0:-EINVAL;
}
int aluminos_ext4_inode_view(const void *super,size_t slen,uint64_t capacity,
                            uint32_t number,const void *raw,size_t length,
                            uint64_t output[2]) {
    if (!output) return -EINVAL;
    int error=aluminos_ext4_inode(super,slen,capacity,number,raw,length);
    if (error) return error;
    struct ext4_inode inode; __builtin_memcpy(&inode,raw,sizeof(inode));
    if (!inode.i_links_count || inode.i_dtime) return -EINVAL;
    output[0]=inode.i_mode;
    output[1]=inode.i_size_lo|((uint64_t)inode.i_size_high<<32);
    return 0;
}
int aluminos_ext4_layout(const void *super,size_t length,uint64_t capacity,uint64_t output[3]) {
    if (!output) return -EINVAL;
    struct ext4_super_block es; struct super_block sb; struct ext4_sb_info sbi;
    uint64_t blocks;
    int error=context(super,length,capacity,&es,&sb,&sbi,&blocks);
    if (error) return error;
    output[0]=blocks;
    output[1]=(blocks+es.s_blocks_per_group-1)/es.s_blocks_per_group;
    output[2]=es.s_journal_inum;
    return 0;
}
/* Return four start/count pairs. Flex groups may put bitmap/table blocks in
 * another group, so the native owner checks overlaps globally after collecting
 * every descriptor. No data extent is admitted before that collection. */
int aluminos_ext4_group_zones(const void *super,size_t length,uint64_t capacity,
                             uint32_t group,const void *descriptor,uint64_t output[8]) {
    if (!output) return -EINVAL;
    uint64_t table;
    int error=aluminos_ext4_group(super,length,capacity,group,descriptor,64,&table);
    if (error) return error;
    struct ext4_super_block es; struct super_block sb; struct ext4_sb_info sbi;
    uint64_t blocks;
    error=context(super,length,capacity,&es,&sb,&sbi,&blocks);
    if (error) return error;
    struct ext4_group_desc gd; __builtin_memcpy(&gd,descriptor,64);
    uint64_t groups=(blocks+es.s_blocks_per_group-1)/es.s_blocks_per_group;
    uint64_t zones[8]={gd.bg_block_bitmap_lo|((uint64_t)gd.bg_block_bitmap_hi<<32),1,
        gd.bg_inode_bitmap_lo|((uint64_t)gd.bg_inode_bitmap_hi<<32),1,
        table,es.s_inodes_per_group/16,(uint64_t)group*es.s_blocks_per_group,0};
    if (ext4_bg_has_super(&sb,group)) zones[7]=1+(groups+63)/64+es.s_reserved_gdt_blocks;
    for (unsigned i=0;i<8;i+=2) {
        if (zones[i]>blocks || zones[i+1]>blocks-zones[i]) return -EINVAL;
    }
    __builtin_memcpy(output,zones,sizeof(zones));
    return 0;
}
int aluminos_ext4_inode_tree(const void *super,size_t slen,uint64_t capacity,
                            uint32_t number,const void *raw,size_t length,
                            uint32_t output[2],unsigned char root[60]) {
    if (!output || !root) return -EINVAL;
    uint64_t view[2];
    int error=aluminos_ext4_inode_view(super,slen,capacity,number,raw,length,view);
    if (error) return error;
    struct ext4_super_block es; struct super_block sb; struct ext4_sb_info sbi;
    uint64_t blocks;
    error=context(super,slen,capacity,&es,&sb,&sbi,&blocks);
    if (error) return error;
    struct ext4_inode inode; __builtin_memcpy(&inode,raw,sizeof(inode));
    uint32_t seed=ext4_chksum(sbi.s_csum_seed,&number,4);
    output[0]=ext4_chksum(seed,&inode.i_generation,4);output[1]=inode.i_flags;
    __builtin_memcpy(root,inode.i_block,60);
    return 0;
}

/* Native staged timestamp update for an admitted regular inode or directory.
 * Allocation, size and extent tree remain unchanged. Extended
 * epoch timestamps and inode flags requiring policy are not yet writable. */
static int native_inode_touch(const void *super,size_t slen,uint64_t capacity,
                             uint32_t number,void *data,size_t len,
                             uint64_t seconds,uint32_t nanoseconds,uint16_t kind,int mtime,int link,int orphan) {
    int error=aluminos_ext4_inode(super,slen,capacity,number,data,len);
    if (error) return error;
    if (seconds>0x7fffffff || nanoseconds>=1000000000) return -EOPNOTSUPP;
    struct ext4_super_block es; struct super_block sb; struct ext4_sb_info sbi;
    uint64_t blocks;
    error=context(super,slen,capacity,&es,&sb,&sbi,&blocks);
    if (error) return error;
    union { struct ext4_inode raw; unsigned char bytes[256]; } storage;
    __builtin_memcpy(storage.bytes,data,256);
    struct ext4_inode *raw=&storage.raw;
    struct inode inode={.i_sb=&sb};
    struct ext4_inode_info ei={.i_csum_seed=ext4_chksum(sbi.s_csum_seed,&number,4),.i_extra_isize=raw->i_extra_isize};
    ei.i_csum_seed=ext4_chksum(ei.i_csum_seed,&raw->i_generation,4);
    if ((raw->i_mode&0xf000)!=kind || ((raw->i_mode&04000)||((raw->i_mode&02000)&&kind!=0x4000)) ||
        (orphan ? (raw->i_links_count||link) : (!raw->i_links_count||raw->i_dtime)) ||
        (kind==0xa000 ? (raw->i_flags!=0&&raw->i_flags!=0x80000U) : ((raw->i_flags&~(0x80000U|0x40U|0x80U)) || !(raw->i_flags&0x80000U))) ||
        !EXT4_FITS_IN_INODE(raw,&ei,i_mtime_extra) ||
        !EXT4_FITS_IN_INODE(raw,&ei,i_ctime_extra)) return -EOPNOTSUPP;
    if(link) {
        if(link>0&&raw->i_links_count>=EXT4_LINK_MAX)return -31;
        /* Last-link removal needs orphan handling and allocation release. */
        if(link<0&&raw->i_links_count<=1)return -EOPNOTSUPP;
        inode.i_nlink=raw->i_links_count+link;native_inode_links_set(raw,&inode);
    }
    if(mtime)raw->i_mtime=cpu_to_le32((uint32_t)seconds);
    raw->i_ctime=cpu_to_le32((uint32_t)seconds);
    if(mtime)raw->i_mtime_extra=cpu_to_le32(nanoseconds<<2);
    raw->i_ctime_extra=cpu_to_le32(nanoseconds<<2);
    ext4_inode_csum_set(&inode,raw,&ei);
    __builtin_memcpy(data,storage.bytes,256);
    return 0;
}

/* Stage an owner-authorized permission change. The caller must journal this
 * private inode image; this function neither writes disk nor publishes success.
 * Keep identity, allocation, mtime, type and special mode bits untouched. */
int aluminos_ext4_inode_chmod(const void *super,size_t slen,uint64_t capacity,
                            uint32_t number,void *data,size_t len,uint32_t caller,
                            uint16_t permissions,uint64_t seconds,uint32_t ns) {
    int error=aluminos_ext4_inode(super,slen,capacity,number,data,len);
    if(error)return error;
    if(permissions&~0777)return -EOPNOTSUPP;
    struct ext4_super_block es;struct super_block sb;struct ext4_sb_info sbi;uint64_t blocks;
    error=context(super,slen,capacity,&es,&sb,&sbi,&blocks);if(error)return error;
    if(number==es.s_journal_inum)return -EOPNOTSUPP;
    union {struct ext4_inode raw;unsigned char bytes[256];} staged;
    __builtin_memcpy(staged.bytes,data,256);
    uint32_t uid,gid;native_inode_owners(&staged.raw,&uid,&gid);
    if(uid!=caller)return -13; /* EACCES: no implicit root bypass. */
    uint16_t mode=le16_to_cpu(staged.raw.i_mode),kind=mode&0xf000;
    if((kind!=0x8000&&kind!=0x4000)||(mode&07000)||
       (staged.raw.i_flags&(0x10U|0x20U)))return -EOPNOTSUPP;
    error=native_inode_touch(super,slen,capacity,number,staged.bytes,256,
                             seconds,ns,kind,0,0,!staged.raw.i_links_count);
    if(error)return error;
    native_inode_mode_set(&staged.raw,kind|permissions);
    struct inode inode={.i_sb=&sb};
    struct ext4_inode_info ei={.i_csum_seed=ext4_chksum(sbi.s_csum_seed,&number,4),.i_extra_isize=staged.raw.i_extra_isize};
    ei.i_csum_seed=ext4_chksum(ei.i_csum_seed,&staged.raw.i_generation,4);
    ext4_inode_csum_set(&inode,&staged.raw,&ei);
    __builtin_memcpy(data,staged.bytes,256);return 0;
}

int aluminos_ext4_inode_touch(const void *s,size_t len,uint64_t capacity,uint32_t number,void *raw,size_t length,uint64_t seconds,uint32_t ns) {
    return native_inode_touch(s,len,capacity,number,raw,length,seconds,ns,0x8000,1,0,0);
}
int aluminos_ext4_namespace_touch(const void *s,size_t len,uint64_t capacity,uint32_t number,void *raw,size_t length,uint64_t seconds,uint32_t ns,int directory) {
    if(directory!=0&&directory!=1)return -EINVAL;
    if(!raw||length!=256)return -EINVAL;
    uint16_t mode;__builtin_memcpy(&mode,raw,2);
    return native_inode_touch(s,len,capacity,number,raw,length,seconds,ns,directory?0x4000:(mode&0xf000)==0xa000?0xa000:(mode&0xf000)==0x4000?0x4000:0x8000,directory,0,0);
}

int aluminos_ext4_inode_links_change(const void *s,size_t len,uint64_t capacity,uint32_t number,void *raw,size_t length,uint64_t seconds,uint32_t ns,int delta) {
    if(delta!=1&&delta!=-1)return -EINVAL;
    if(!raw||length!=256)return -EINVAL;
    uint16_t mode;__builtin_memcpy(&mode,raw,2);
    return native_inode_touch(s,len,capacity,number,raw,length,seconds,ns,(mode&0xf000)==0xa000?0xa000:0x8000,0,delta,0);
}

/* Retire an already reclaimed, last-linked regular or empty directory inode. The name removal
 * and bitmap release must share the native owner's transaction. */
int aluminos_ext4_inode_retire(const void *s,size_t slen,uint64_t capacity,uint32_t number,
                              void *data,size_t length,uint64_t seconds,uint32_t ns) {
    if(!data||length!=256||!seconds)return -EINVAL;
    union {struct ext4_inode raw;unsigned char bytes[256];} storage;
    __builtin_memcpy(storage.bytes,data,256);
    int directory=(storage.raw.i_mode&0xf000)==0x4000;
    int error=native_inode_touch(s,slen,capacity,number,storage.bytes,256,seconds,ns,directory?0x4000:0x8000,1,0,0);if(error)return error;
    struct ext4_inode *raw=&storage.raw;
    if(raw->i_links_count!=(directory?2:1)||raw->i_size_lo||raw->i_size_high||raw->i_blocks_lo||raw->i_blocks_high||
       raw->i_file_acl_lo||raw->osd2.linux2.l_i_file_acl_high)return -EOPNOTSUPP;
    const unsigned char *tree=(const unsigned char *)raw->i_block;
    if(tree[2]||tree[3]||tree[6]||tree[7])return -EINVAL;
    struct ext4_super_block es;struct super_block sb;struct ext4_sb_info sbi;uint64_t blocks;
    error=context(s,slen,capacity,&es,&sb,&sbi,&blocks);if(error)return error;
    if(number<es.s_first_ino||number==es.s_journal_inum)return -EINVAL;
    /* e2fsprogs interprets small dtime values as orphan-list pointers. */
    if(seconds<=es.s_inodes_count)return -EOPNOTSUPP;
    struct inode inode={.i_sb=&sb,.i_nlink=0};
    struct ext4_inode_info ei={.i_csum_seed=ext4_chksum(sbi.s_csum_seed,&number,4),.i_dtime=(uint32_t)seconds,.i_extra_isize=raw->i_extra_isize};
    ei.i_csum_seed=ext4_chksum(ei.i_csum_seed,&raw->i_generation,4);
    native_inode_links_set(raw,&inode);native_inode_dtime_set(raw,&ei);ext4_inode_csum_set(&inode,raw,&ei);
    __builtin_memcpy(data,storage.bytes,256);return 0;
}

/* Stage one allocation/free range, with no I/O or publication. The native
 * volume owner must supply its complete system/journal reservation predicate.
 * All three buffers are disjoint and remain unchanged on rejection. */
__le32 ext4_superblock_csum(struct ext4_super_block *);
int aluminos_ext4_bitmap_change(void *super,size_t slen,uint64_t capacity,
                               uint32_t group,void *descriptor,size_t dlen,
                               void *data,size_t length,uint32_t first,uint32_t count,
                               int allocate,int (*valid)(void *,uint64_t,uint32_t),void *owner) {
    if(!super||!descriptor||!data||!valid||dlen!=64||length!=4096||!count||
       (allocate!=0&&allocate!=1))return -EINVAL;
    uint64_t table,blocks;
    int error=aluminos_ext4_group(super,slen,capacity,group,descriptor,dlen,&table);
    if(error)return error;
    struct ext4_super_block es;struct super_block sb;struct ext4_sb_info sbi;
    error=context(super,slen,capacity,&es,&sb,&sbi,&blocks);if(error)return error;
    struct ext4_group_desc gd;__builtin_memcpy(&gd,descriptor,64);
    if((gd.bg_flags&2)||es.s_clusters_per_group%8)return -EOPNOTSUPP;
    uint64_t base=(uint64_t)group*es.s_blocks_per_group;
    uint32_t bits=(blocks-base<es.s_blocks_per_group)?blocks-base:es.s_blocks_per_group;
    if(first>=bits||count>bits-first||!valid(owner,base+first,count))return -EINVAL;
    union {uint32_t align[1024];unsigned char bytes[4096];} bitmap;
    __builtin_memcpy(bitmap.bytes,data,4096);
    struct buffer_head bh={bitmap.bytes};
    if(!ext4_block_bitmap_csum_verify(&sb,&gd,&bh))return -EINVAL;
    uint32_t free=0;
    for(uint32_t i=0;i<32768;i++) {
        unsigned set=(bitmap.bytes[i/8]>>(i%8))&1;
        if(i<bits)free+=!set;else if(!set)return -EINVAL;
    }
    if(free!=ext4_free_group_clusters(&sb,&gd))return -EINVAL;
    uint64_t total=es.s_free_blocks_count_lo|((uint64_t)es.s_free_blocks_count_hi<<32);
    if(total>blocks||total<free)return -EINVAL;
    for(uint32_t i=first;i<first+count;i++)
        if(((bitmap.bytes[i/8]>>(i%8))&1)==(unsigned)allocate)return -EINVAL;
    if(allocate) {if(count>free||count>total)return -EINVAL;}
    else if(count>bits-free||count>blocks-total)return -EINVAL;
    native_mark_bitmap(&sb,&gd,&bh,bitmap.bytes,group,first,count,count,allocate);
    ext4_free_blocks_count_set(&es,allocate?total-count:total+count);
    es.s_checksum=ext4_superblock_csum(&es);
    __builtin_memcpy(super,&es,1024);__builtin_memcpy(descriptor,&gd,64);__builtin_memcpy(data,bitmap.bytes,4096);
    return 0;
}

/* Initialize an EXT4_BG_BLOCK_UNINIT group's block bitmap in private buffers
 * from the volume owner's complete reserved-range predicate. Verifies the
 * resulting free-block count matches the group descriptor before clearing
 * EXT4_BG_BLOCK_UNINIT and updating bitmap/descriptor checksums. */
int aluminos_ext4_bitmap_init_uninit(const void *super,size_t slen,uint64_t capacity,
                                     uint32_t group,void *descriptor,size_t dlen,
                                     void *data,size_t length,
                                     int (*valid)(void *,uint64_t,uint32_t),void *owner) {
    if(!super||!descriptor||!data||!valid||dlen!=64||length!=4096)return -EINVAL;
    uint64_t table,blocks;
    int error=aluminos_ext4_group(super,slen,capacity,group,descriptor,dlen,&table);
    if(error)return error;
    struct ext4_super_block es;struct super_block sb;struct ext4_sb_info sbi;
    error=context(super,slen,capacity,&es,&sb,&sbi,&blocks);if(error)return error;
    struct ext4_group_desc gd;__builtin_memcpy(&gd,descriptor,64);
    if(!(gd.bg_flags&2)||es.s_clusters_per_group%8)return -EOPNOTSUPP;
    uint64_t base=(uint64_t)group*es.s_blocks_per_group;
    uint32_t bits=(blocks-base<es.s_blocks_per_group)?(uint32_t)(blocks-base):es.s_blocks_per_group;
    union {uint32_t align[1024];unsigned char bytes[4096];} bitmap;
    __builtin_memset(bitmap.bytes,0,4096);
    uint32_t free=0;
    for(uint32_t i=0;i<bits;i++) {
        if(!valid(owner,base+i,1)) {
            bitmap.bytes[i/8]|=(unsigned char)(1u<<(i%8));
        } else {
            free++;
        }
    }
    for(uint32_t i=bits;i<32768;i++) {
        bitmap.bytes[i/8]|=(unsigned char)(1u<<(i%8));
    }
    if(free!=ext4_free_group_clusters(&sb,&gd))return -EOPNOTSUPP;
    gd.bg_flags&=(uint16_t)~2u;
    struct buffer_head bh={bitmap.bytes};
    ext4_block_bitmap_csum_set(&sb,&gd,&bh);
    ext4_group_desc_csum_set(&sb,group,&gd);
    __builtin_memcpy(descriptor,&gd,64);
    __builtin_memcpy(data,bitmap.bytes,4096);
    return 0;
}

/* Initialize an EXT4_BG_INODE_UNINIT group's inode bitmap in private buffers
 * when EXT4_BG_ITABLE_ZEROED guarantees the on-disk inode table is already
 * zeroed. Verifies counters match an empty group before clearing INODE_UNINIT. */
int aluminos_ext4_inode_bitmap_init_uninit(const void *super,size_t slen,uint64_t capacity,
                                           uint32_t group,void *descriptor,size_t dlen,
                                           void *data,size_t length) {
    if(!super||!descriptor||!data||dlen!=64||length!=4096)return -EINVAL;
    uint64_t table,blocks;
    int error=aluminos_ext4_group(super,slen,capacity,group,descriptor,dlen,&table);
    if(error)return error;
    struct ext4_super_block es;struct super_block sb;struct ext4_sb_info sbi;
    error=context(super,slen,capacity,&es,&sb,&sbi,&blocks);if(error)return error;
    struct ext4_group_desc gd;__builtin_memcpy(&gd,descriptor,64);
    if(!(gd.bg_flags&1)||!(gd.bg_flags&4))return -EOPNOTSUPP;
    unsigned bits=es.s_inodes_per_group;
    uint64_t base=(uint64_t)group*bits;
    if(!bits||bits>32768||bits%8||base>=es.s_inodes_count)return -EINVAL;
    unsigned count=es.s_inodes_count-base<bits?(unsigned)(es.s_inodes_count-base):bits;
    if(base+1<es.s_first_ino||(es.s_journal_inum>base&&es.s_journal_inum<=base+count))return -EOPNOTSUPP;
    if(ext4_free_inodes_count(&sb,&gd)!=count||ext4_itable_unused_count(&sb,&gd)!=count||
       ext4_used_dirs_count(&sb,&gd)!=0)return -EOPNOTSUPP;
    union {uint32_t align[1024];unsigned char bytes[4096];} bitmap;
    __builtin_memset(bitmap.bytes,0,4096);
    for(unsigned i=count;i<32768;i++) {
        bitmap.bytes[i/8]|=(unsigned char)(1u<<(i%8));
    }
    gd.bg_flags&=(uint16_t)~1u;
    struct buffer_head bh={bitmap.bytes};
    ext4_inode_bitmap_csum_set(&sb,&gd,&bh);
    ext4_group_desc_csum_set(&sb,group,&gd);
    __builtin_memcpy(descriptor,&gd,64);
    __builtin_memcpy(data,bitmap.bytes,4096);
    return 0;
}

/* Release only an already retired regular inode or symlink. The native transaction owner
 * must remove its last name, reclaim all data/tree blocks, detach any orphan
 * entry and retire all open handles before publishing these staged buffers.
 * No I/O occurs here; all rejection paths preserve all caller bytes. */
int aluminos_ext4_inode_release(void *super,size_t slen,uint64_t capacity,
                                uint32_t number,void *descriptor,size_t dlen,
                                void *data,size_t length,const void *raw,size_t rlen) {
    if(!super||!descriptor||!data||!raw||dlen!=64||length!=4096||rlen!=256)return -EINVAL;
    struct ext4_super_block es;struct super_block sb;struct ext4_sb_info sbi;uint64_t blocks;
    int error=context(super,slen,capacity,&es,&sb,&sbi,&blocks);if(error)return error;
    if(number<es.s_first_ino||number>es.s_inodes_count||number==es.s_journal_inum)return -EINVAL;
    error=aluminos_ext4_inode_allocated(super,slen,capacity,number,descriptor,data,length);if(error)return error;
    error=aluminos_ext4_inode(super,slen,capacity,number,raw,rlen);if(error)return error;
    struct ext4_inode inode;__builtin_memcpy(&inode,raw,sizeof(inode));
    int inline_link=(inode.i_mode&0xf000)==0xa000&&inode.i_flags==0;
    if(((inode.i_mode&0xf000)!=0x8000&&(inode.i_mode&0xf000)!=0xa000&&(inode.i_mode&0xf000)!=0x4000)||inode.i_links_count||!inode.i_dtime||
       inode.i_size_lo||inode.i_size_high||inode.i_blocks_lo||inode.i_blocks_high||
       inode.i_file_acl_lo||inode.osd2.linux2.l_i_file_acl_high||
       (!inline_link&&((inode.i_flags&~(0x80000U|0x40U|0x80U))||!(inode.i_flags&0x80000U))))return -EOPNOTSUPP;
    /* Empty inline extent root: reject any remaining leaf/index records. */
    const unsigned char *tree=(const unsigned char *)inode.i_block;
    if(inline_link){for(unsigned i=0;i<60;i++)if(tree[i])return -EINVAL;}
    else if(tree[0]!=0x0a||tree[1]!=0xf3||tree[2]||tree[3]||tree[4]!=4||tree[5]||tree[6]||tree[7])return -EINVAL;
    struct ext4_group_desc gd;__builtin_memcpy(&gd,descriptor,64);
    union {uint32_t align[1024];unsigned char bytes[4096];} bitmap;
    __builtin_memcpy(bitmap.bytes,data,4096);
    unsigned free=0,bits=es.s_inodes_per_group;
    for(unsigned w_idx=0;w_idx<512;w_idx++) {
        uint64_t word;
        __builtin_memcpy(&word,bitmap.bytes+w_idx*8,8);
        unsigned lo=w_idx*64;
        if(lo+64<=bits) {
            free+=(unsigned)__builtin_popcountll(~word);
        } else if(lo>=bits) {
            if(word!=~0ULL)return -EINVAL;
        } else {
            unsigned rem=bits-lo;
            uint64_t low_mask=(1ULL<<rem)-1;
            if((word|low_mask)!=~0ULL)return -EINVAL;
            free+=(unsigned)__builtin_popcountll((~word)&low_mask);
        }
    }
    if(free!=ext4_free_inodes_count(&sb,&gd)||free>=bits||
       es.s_free_inodes_count<free||es.s_free_inodes_count>=es.s_inodes_count)return -EINVAL;
    unsigned group=(number-1)/bits,bit=(number-1)%bits;
    mb_clear_bits(bitmap.bytes,bit,1);
    if((inode.i_mode&0xf000)==0x4000){if(!ext4_used_dirs_count(&sb,&gd))return -EINVAL;native_free_directory_count(&sb,&gd);}
    native_free_inode_count(&sb,&gd);
    struct buffer_head bh={bitmap.bytes};
    ext4_inode_bitmap_csum_set(&sb,&gd,&bh);ext4_group_desc_csum_set(&sb,group,&gd);
    /* Linux publishes this aggregate from its free-inodes counter. Our
     * exclusive transaction owns the on-disk aggregate directly. */
    es.s_free_inodes_count++;es.s_checksum=ext4_superblock_csum(&es);
    __builtin_memcpy(super,&es,1024);__builtin_memcpy(descriptor,&gd,64);__builtin_memcpy(data,bitmap.bytes,4096);
    return 0;
}

/* Finalize staged growth after the owner allocated data/tree blocks and edited
 * the extent root. Neither this helper nor the bitmap helper publishes I/O. */
int aluminos_ext4_extent_step(const void *,size_t,unsigned,unsigned,uint32_t,uint32_t,uint32_t,int (*)(void *,uint64_t,uint32_t),void *,uint64_t *);
int aluminos_ext4_extent_limit(const void *,size_t,uint64_t);
static int native_inode_resize(const void *super,size_t slen,uint64_t capacity,
                            uint32_t number,void *data,size_t len,const void *root,
                            uint64_t size,uint32_t allocated,uint32_t max_grow,uint64_t seconds,uint32_t ns,
                            int (*valid)(void *,uint64_t,uint32_t),void *owner,int grow,int orphan,uint16_t kind) {
    if(!data||len!=256||!root||!valid||(grow&&allocated>max_grow))return -EINVAL;
    union {struct ext4_inode raw;unsigned char bytes[256];} storage;
    __builtin_memcpy(storage.bytes,data,256);
    int error=native_inode_touch(super,slen,capacity,number,storage.bytes,256,seconds,ns,kind,1,0,orphan);
    if(error)return error;
    struct ext4_super_block es;struct super_block sb;struct ext4_sb_info sbi;uint64_t blocks;
    error=context(super,slen,capacity,&es,&sb,&sbi,&blocks);if(error)return error;
    struct ext4_inode *raw=&storage.raw;
    uint64_t old_size=raw->i_size_lo|((uint64_t)raw->i_size_high<<32);
    uint64_t sectors=raw->i_blocks_lo|((uint64_t)raw->i_blocks_high<<32);
    if(size>0xffffffffULL*4096||sectors%8||sectors>blocks*8)return -EINVAL;
    if(grow ? (size<old_size||allocated>blocks-sectors/8) : (size>old_size||allocated>sectors/8))return -EINVAL;
    uint64_t new_sectors=grow?sectors+(uint64_t)allocated*8:sectors-(uint64_t)allocated*8;
    if(!size&&new_sectors)return -EINVAL;
    struct ext4_inode_info ei={.i_csum_seed=ext4_chksum(sbi.s_csum_seed,&number,4),.i_extra_isize=raw->i_extra_isize,
        .vfs_inode={.i_sb=&sb,.i_blocks=new_sectors,.i_blkbits=12,.native_flags=raw->i_flags}};
    ei.i_csum_seed=ext4_chksum(ei.i_csum_seed,&raw->i_generation,4);
    uint16_t depth;__builtin_memcpy(&depth,(const unsigned char *)root+6,2);uint64_t output[3];
    error=aluminos_ext4_extent_step(root,60,depth,depth,0,0,ei.i_csum_seed,valid,owner,output);
    if(error<0)return error;
    if(!size) {
        const unsigned char *r=root;
        if(depth||r[2]||r[3])return -EINVAL;
    } else {error=aluminos_ext4_extent_limit(root,60,(size+4095)/4096);if(error)return error;}
    error=ext4_inode_blocks_set(raw,&ei);if(error)return error;
    raw->i_flags=ei.vfs_inode.native_flags;
    ext4_isize_set(raw,size);__builtin_memcpy(raw->i_block,root,60);
    ext4_inode_csum_set(&ei.vfs_inode,raw,&ei);
    __builtin_memcpy(data,storage.bytes,256);return 0;
}

/* Both directions share imported size/block-count/checksum code. The owner
 * supplies the completely staged extent tree and exact data+metadata block
 * delta; it must also zero bytes past a partial EOF and publish freed bitmap
 * ranges in the same transaction. No allocation or I/O is hidden here. */
int aluminos_ext4_inode_grow(const void *s,size_t slen,uint64_t capacity,uint32_t number,
                            void *raw,size_t length,const void *root,uint64_t size,
                            uint32_t allocated,uint64_t seconds,uint32_t ns,
                            int (*valid)(void *,uint64_t,uint32_t),void *owner) {
    return native_inode_resize(s,slen,capacity,number,raw,length,root,size,allocated,64,seconds,ns,valid,owner,1,0,0x8000);
}
int aluminos_ext4_inode_grow_many(const void *s,size_t slen,uint64_t capacity,uint32_t number,
                            void *raw,size_t length,const void *root,uint64_t size,
                            uint32_t allocated,uint64_t seconds,uint32_t ns,
                            int (*valid)(void *,uint64_t,uint32_t),void *owner) {
    return native_inode_resize(s,slen,capacity,number,raw,length,root,size,allocated,32768,seconds,ns,valid,owner,1,0,0x8000);
}
int aluminos_ext4_inode_shrink(const void *s,size_t slen,uint64_t capacity,uint32_t number,
                              void *raw,size_t length,const void *root,uint64_t size,
                              uint32_t released,uint64_t seconds,uint32_t ns,
                              int (*valid)(void *,uint64_t,uint32_t),void *owner) {
    return native_inode_resize(s,slen,capacity,number,raw,length,root,size,released,0,seconds,ns,valid,owner,0,0,0x8000);
}

/* Native placement policy over an admitted Linux bitmap. Mutation remains in
 * ext4_mb_mark_context's imported core. Return -28 only for a genuinely full
 * group; -95 distinguishes fragmentation/unsupported lazy initialization. */
int aluminos_ext4_bitmap_find(const void *super,size_t slen,uint64_t capacity,
                             uint32_t group,const void *descriptor,const void *data,
                             uint32_t count,int (*valid)(void *,uint64_t,uint32_t),void *owner,uint64_t *output) {
    if(!data||!valid||!output||!count||count>32768)return -EINVAL;
    uint64_t table,blocks;
    int error=aluminos_ext4_group(super,slen,capacity,group,descriptor,64,&table);if(error)return error;
    struct ext4_super_block es;struct super_block sb;struct ext4_sb_info sbi;
    error=context(super,slen,capacity,&es,&sb,&sbi,&blocks);if(error)return error;
    struct ext4_group_desc gd;__builtin_memcpy(&gd,descriptor,64);
    if((gd.bg_flags&2)||es.s_clusters_per_group%8)return -EOPNOTSUPP;
    struct buffer_head bh={data};
    if(!ext4_block_bitmap_csum_verify(&sb,&gd,&bh))return -EINVAL;
    uint64_t base=(uint64_t)group*es.s_blocks_per_group;
    unsigned bits=(blocks-base<es.s_blocks_per_group)?blocks-base:es.s_blocks_per_group;
    unsigned free=0,run=0,start=0,chosen=32768;
    const unsigned char *bitmap=data;
    for(unsigned w_idx=0;w_idx<512;w_idx++) {
        uint64_t word;
        __builtin_memcpy(&word,bitmap+w_idx*8,8);
        unsigned lo=w_idx*64;
        if(lo>=bits) {
            if(word!=~0ULL)return -EINVAL;
            continue;
        }
        unsigned wbits=(bits-lo<64)?(bits-lo):64;
        uint64_t valid_mask=(wbits==64)?~0ULL:((1ULL<<wbits)-1);
        if(wbits<64 && ((word|valid_mask)!=~0ULL))return -EINVAL;
        uint64_t inv=(~word)&valid_mask;
        if(inv==0) {
            if(run) {
                if(!valid(owner,base+start,run))return -EINVAL;
                run=0;
            }
            continue;
        }
        free+=(unsigned)__builtin_popcountll(inv);
        if(inv==valid_mask && wbits==64) {
            if(!run)start=lo;
            run+=64;
            if(chosen==32768 && run>=count)chosen=start;
            continue;
        }
        uint64_t cur=inv;
        while(cur) {
            unsigned tz=(unsigned)__builtin_ctzll(cur);
            uint64_t shifted=cur>>tz;
            unsigned rlen=(~shifted)?(unsigned)__builtin_ctzll(~shifted):(64-tz);
            unsigned seg_start=lo+tz;
            if(run && start+run==seg_start) {
                run+=rlen;
            } else {
                if(run && !valid(owner,base+start,run))return -EINVAL;
                start=seg_start;
                run=rlen;
            }
            if(chosen==32768 && run>=count)chosen=start;
            unsigned adv=tz+rlen;
            cur=(adv>=64)?0:(cur&(~0ULL<<adv));
        }
        if(wbits<64 || ((inv>>63)==0)) {
            if(run) {
                if(!valid(owner,base+start,run))return -EINVAL;
                run=0;
            }
        }
    }
    if(run && !valid(owner,base+start,run))return -EINVAL;
    if(free!=ext4_free_group_clusters(&sb,&gd))return -EINVAL;
    if(chosen==32768)return free?-EOPNOTSUPP:-28;
    *output=base+chosen;return 0;
}

/* Orphan-list codec. Callers own complete chain validation, bitmap allocation,
 * open-handle lifetime and journal publication. These routines only stage
 * disjoint private buffers and never authorize an ordinary mount. */
int aluminos_ext4_orphan_metadata(const void *,size_t,uint64_t,void *);
static int orphan_context(const void *super,size_t length,uint64_t capacity,
                          struct ext4_super_block *es,struct super_block *sb,
                          struct ext4_sb_info *sbi,struct ext4_super_block *view) {
    int error=aluminos_ext4_orphan_metadata(super,length,capacity,view);if(error)return error;
    uint64_t blocks;error=context(view,1024,capacity,es,sb,sbi,&blocks);if(error)return error;
    __builtin_memcpy(es,super,1024);return 0;
}
static int orphan_inode(const struct ext4_super_block *view,uint64_t capacity,uint32_t number,
                        const void *data,size_t length,struct ext4_inode_info *ei,
                        struct super_block *sb,struct ext4_sb_info *sbi) {
    if(number<view->s_first_ino||number>view->s_inodes_count||number==view->s_journal_inum)return -EINVAL;
    int error=aluminos_ext4_inode(view,1024,capacity,number,data,length);if(error)return error;
    struct ext4_inode raw;__builtin_memcpy(&raw,data,sizeof(raw));
    if((raw.i_mode&0xf000)!=0x8000||!(raw.i_flags&0x80000U)||
       (raw.i_flags&~(0x80000U|0x40U|0x80U))||raw.i_file_acl_lo||raw.osd2.linux2.l_i_file_acl_high)return -EOPNOTSUPP;
    if(raw.i_dtime&&(raw.i_dtime<view->s_first_ino||raw.i_dtime>view->s_inodes_count||raw.i_dtime==view->s_journal_inum||raw.i_dtime==number))return -EINVAL;
    *ei=(struct ext4_inode_info){.i_csum_seed=ext4_chksum(sbi->s_csum_seed,&number,4),.i_dtime=raw.i_dtime,
        .i_extra_isize=raw.i_extra_isize,.vfs_inode={.i_sb=sb,.i_nlink=raw.i_links_count}};
    ei->i_csum_seed=ext4_chksum(ei->i_csum_seed,&raw.i_generation,4);return 0;
}
int aluminos_ext4_orphan_next(const void *super,size_t slen,uint64_t capacity,uint32_t number,
                             const void *data,size_t length,uint32_t *next) {
    if(!next)return -EINVAL;
    struct ext4_super_block es,view;struct super_block sb;struct ext4_sb_info sbi;
    int error=orphan_context(super,slen,capacity,&es,&sb,&sbi,&view);if(error)return error;
    if(!es.s_last_orphan)return -EINVAL;
    struct ext4_inode_info ei;error=orphan_inode(&view,capacity,number,data,length,&ei,&sb,&sbi);if(error)return error;
    if(ei.vfs_inode.i_nlink)return -EINVAL;
    *next=ei.i_dtime;return 0;
}
int aluminos_ext4_orphan_add(void *super,size_t slen,uint64_t capacity,uint32_t number,
                            void *data,size_t length,uint64_t seconds,uint32_t ns) {
    if(!data||length!=256)return -EINVAL;
    struct ext4_super_block es,view;struct super_block sb;struct ext4_sb_info sbi;
    int error=orphan_context(super,slen,capacity,&es,&sb,&sbi,&view);if(error)return error;
    struct ext4_inode_info ei;error=orphan_inode(&view,capacity,number,data,length,&ei,&sb,&sbi);if(error)return error;
    if(ei.vfs_inode.i_nlink!=1||ei.i_dtime||es.s_last_orphan==number)return -EINVAL;
    union {struct ext4_inode raw;unsigned char bytes[256];} storage;
    __builtin_memcpy(storage.bytes,data,256);
    error=native_inode_touch(&view,1024,capacity,number,storage.bytes,256,seconds,ns,0x8000,0,0,0);if(error)return error;
    native_orphan_add(&sbi,&ei,number);ei.vfs_inode.i_nlink=0;
    native_inode_links_set(&storage.raw,&ei.vfs_inode);native_inode_dtime_set(&storage.raw,&ei);
    ext4_inode_csum_set(&ei.vfs_inode,&storage.raw,&ei);
    es.s_feature_incompat|=4U;es.s_checksum=ext4_superblock_csum(&es);
    __builtin_memcpy(super,&es,1024);__builtin_memcpy(data,storage.bytes,256);return 0;
}
int aluminos_ext4_orphan_remove(void *super,size_t slen,uint64_t capacity,uint32_t number,
                               void *data,size_t length,uint32_t predecessor,void *previous,size_t plen) {
    if(!data||length!=256||((predecessor!=0)&&(!previous||plen!=256))||(!predecessor&&(previous||plen)))return -EINVAL;
    struct ext4_super_block es,view;struct super_block sb;struct ext4_sb_info sbi;
    int error=orphan_context(super,slen,capacity,&es,&sb,&sbi,&view);if(error)return error;
    struct ext4_inode_info ei,pi;
    error=orphan_inode(&view,capacity,number,data,length,&ei,&sb,&sbi);if(error)return error;
    if(!es.s_last_orphan||ei.vfs_inode.i_nlink||number==predecessor)return -EINVAL;
    if(predecessor){
        if(number==es.s_last_orphan||ei.i_dtime==predecessor)return -EINVAL;
        error=orphan_inode(&view,capacity,predecessor,previous,plen,&pi,&sb,&sbi);if(error)return error;
        if(pi.vfs_inode.i_nlink||pi.i_dtime!=number)return -EINVAL;
    }else if(es.s_last_orphan!=number)return -EINVAL;
    union {struct ext4_inode raw;unsigned char bytes[256];} storage,before;
    __builtin_memcpy(storage.bytes,data,256);if(predecessor)__builtin_memcpy(before.bytes,previous,256);
    native_orphan_remove(&sbi,&ei,predecessor?&pi:0,ei.i_dtime);
    native_inode_dtime_set(&storage.raw,&ei);ext4_inode_csum_set(&ei.vfs_inode,&storage.raw,&ei);
    if(predecessor){native_inode_dtime_set(&before.raw,&pi);ext4_inode_csum_set(&pi.vfs_inode,&before.raw,&pi);}
    es.s_checksum=ext4_superblock_csum(&es);
    __builtin_memcpy(super,&es,1024);__builtin_memcpy(data,storage.bytes,256);
    if(predecessor)__builtin_memcpy(previous,before.bytes,256);
    return 0;
}

/* Authenticated orphan metadata for the async chain owner. This does not turn
 * an unlinked inode into an ordinary file capability or validate its extents. */
int aluminos_ext4_orphan_view(const void *super,size_t slen,uint64_t capacity,uint32_t number,
                             const void *data,size_t length,uint64_t output[5],void *root) {
    if(!output||!root)return -EINVAL;
    struct ext4_super_block es,view;struct super_block sb;struct ext4_sb_info sbi;
    int error=orphan_context(super,slen,capacity,&es,&sb,&sbi,&view);if(error)return error;
    if(!es.s_last_orphan)return -EINVAL;
    struct ext4_inode_info ei;error=orphan_inode(&view,capacity,number,data,length,&ei,&sb,&sbi);if(error)return error;
    if(ei.vfs_inode.i_nlink)return -EINVAL;
    struct ext4_inode raw;__builtin_memcpy(&raw,data,sizeof(raw));
    uint64_t result[5]={raw.i_mode,raw.i_size_lo|((uint64_t)raw.i_size_high<<32),raw.i_flags,ei.i_csum_seed,ei.i_dtime};
    __builtin_memcpy(output,result,sizeof(result));__builtin_memcpy(root,raw.i_block,60);return 0;
}

/* Explicit orphan shrink: preserve zero links and NEXT_ORPHAN in the actual
 * inode. The private superblock view is never a disk write or mount authority.
 * The caller must prove chain membership and publish freed bitmap ranges in
 * the same transaction, just as for linked-file shrink. */
int aluminos_ext4_orphan_shrink(const void *super,size_t slen,uint64_t capacity,uint32_t number,
                               void *data,size_t length,const void *root,uint64_t size,
                               uint32_t released,uint64_t seconds,uint32_t ns,
                               int (*valid)(void *,uint64_t,uint32_t),void *owner) {
    struct ext4_super_block es,view;struct super_block sb;struct ext4_sb_info sbi;
    int error=orphan_context(super,slen,capacity,&es,&sb,&sbi,&view);if(error)return error;
    if(!es.s_last_orphan)return -EINVAL;
    struct ext4_inode_info ei;error=orphan_inode(&view,capacity,number,data,length,&ei,&sb,&sbi);if(error)return error;
    if(ei.vfs_inode.i_nlink)return -EINVAL;
    return native_inode_resize(&view,1024,capacity,number,data,length,root,size,released,0,seconds,ns,valid,owner,0,1,0x8000);
}

/* Growth keeps the orphan linked until its last open handle closes. */
int aluminos_ext4_orphan_grow(const void *super,size_t slen,uint64_t capacity,uint32_t number,
                               void *data,size_t length,const void *root,uint64_t size,
                               uint32_t allocated,uint64_t seconds,uint32_t ns,
                               int (*valid)(void *,uint64_t,uint32_t),void *owner) {
    struct ext4_super_block es,view;struct super_block sb;struct ext4_sb_info sbi;
    int error=orphan_context(super,slen,capacity,&es,&sb,&sbi,&view);if(error)return error;
    if(!es.s_last_orphan)return -EINVAL;
    struct ext4_inode_info ei;error=orphan_inode(&view,capacity,number,data,length,&ei,&sb,&sbi);if(error)return error;
    if(ei.vfs_inode.i_nlink)return -EINVAL;
    return native_inode_resize(&view,1024,capacity,number,data,length,root,size,allocated,64,seconds,ns,valid,owner,1,1,0x8000);
}
int aluminos_ext4_orphan_grow_many(const void *super,size_t slen,uint64_t capacity,uint32_t number,
                               void *data,size_t length,const void *root,uint64_t size,
                               uint32_t allocated,uint64_t seconds,uint32_t ns,
                               int (*valid)(void *,uint64_t,uint32_t),void *owner) {
    struct ext4_super_block es,view;struct super_block sb;struct ext4_sb_info sbi;
    int error=orphan_context(super,slen,capacity,&es,&sb,&sbi,&view);if(error)return error;
    if(!es.s_last_orphan)return -EINVAL;
    struct ext4_inode_info ei;error=orphan_inode(&view,capacity,number,data,length,&ei,&sb,&sbi);if(error)return error;
    if(ei.vfs_inode.i_nlink)return -EINVAL;
    return native_inode_resize(&view,1024,capacity,number,data,length,root,size,allocated,32768,seconds,ns,valid,owner,1,1,0x8000);
}

/* Detach a fully reclaimed orphan and serialize Linux's deletion timestamp.
 * All three outputs are private until the owner journals inode bitmap release
 * together with them. Rejection leaves every supplied buffer unchanged. */
int aluminos_ext4_orphan_retire(void *super,size_t slen,uint64_t capacity,uint32_t number,
                               void *data,size_t length,uint32_t predecessor,void *previous,size_t plen,
                               uint64_t seconds,uint32_t ns) {
    if(!data||length!=256||((predecessor!=0)&&(!previous||plen!=256))||(!predecessor&&(previous||plen)))return -EINVAL;
    struct ext4_super_block es,view;struct super_block sb;struct ext4_sb_info sbi;
    int error=orphan_context(super,slen,capacity,&es,&sb,&sbi,&view);if(error)return error;
    struct ext4_inode_info ei;error=orphan_inode(&view,capacity,number,data,length,&ei,&sb,&sbi);if(error)return error;
    if(!es.s_last_orphan||ei.vfs_inode.i_nlink)return -EINVAL;
    if(seconds<=es.s_inodes_count)return -EOPNOTSUPP;
    union {struct ext4_inode raw;unsigned char bytes[256];} storage,before;
    __builtin_memcpy(storage.bytes,data,256);if(predecessor)__builtin_memcpy(before.bytes,previous,256);
    struct ext4_inode *raw=&storage.raw;
    const unsigned char *tree=(const unsigned char *)raw->i_block;
    if(raw->i_size_lo||raw->i_size_high||raw->i_blocks_lo||raw->i_blocks_high)return -EOPNOTSUPP;
    if(tree[0]!=0x0a||tree[1]!=0xf3||tree[2]||tree[3]||tree[4]!=4||tree[5]||tree[6]||tree[7])return -EINVAL;
    error=native_inode_touch(&view,1024,capacity,number,storage.bytes,256,seconds,ns,0x8000,1,0,1);if(error)return error;
    error=aluminos_ext4_orphan_remove(&es,1024,capacity,number,storage.bytes,256,predecessor,predecessor?before.bytes:0,predecessor?256:0);if(error)return error;
    ei.i_dtime=(uint32_t)seconds;native_inode_dtime_set(raw,&ei);ext4_inode_csum_set(&ei.vfs_inode,raw,&ei);
    __builtin_memcpy(super,&es,1024);__builtin_memcpy(data,storage.bytes,256);
    if(predecessor)__builtin_memcpy(previous,before.bytes,256);
    return 0;
}

/* Timestamp mutation under a live, checkpointed journal owner. Only a retained
 * inode capability may request orphan=true; never synthesize a link count. */
int aluminos_ext4_live_inode_touch(const void *super,size_t slen,uint64_t capacity,uint32_t number,
                                  void *data,size_t length,uint64_t seconds,uint32_t ns,int orphan) {
    if(orphan!=0&&orphan!=1)return -EINVAL;
    struct ext4_super_block es,view;struct super_block sb;struct ext4_sb_info sbi;
    int error=orphan_context(super,slen,capacity,&es,&sb,&sbi,&view);if(error)return error;
    if(!(es.s_feature_incompat&4))return -EINVAL;
    if(orphan){
        struct ext4_inode_info ei;error=orphan_inode(&view,capacity,number,data,length,&ei,&sb,&sbi);if(error)return error;
        if(!es.s_last_orphan||ei.vfs_inode.i_nlink)return -EINVAL;
    }
    return native_inode_touch(&view,1024,capacity,number,data,length,seconds,ns,0x8000,1,0,orphan);
}


/* Admit an initialized inode bitmap before selecting or claiming a slot. A
 * lazy inode table is deliberately unsupported until its initialization can
 * participate in the same native journal transaction. */
static int native_inode_pool(const void *super,size_t slen,uint64_t capacity,
                              uint32_t group,const void *descriptor,const void *data,size_t length,
                              struct ext4_super_block *es,struct super_block *sb,
                              struct ext4_sb_info *sbi,struct ext4_group_desc *gd) {
    if(!descriptor||!data||length!=4096)return -EINVAL;
    uint64_t table,blocks;
    int error=aluminos_ext4_group(super,slen,capacity,group,descriptor,64,&table);if(error)return error;
    error=context(super,slen,capacity,es,sb,sbi,&blocks);if(error)return error;
    __builtin_memcpy(gd,descriptor,64);
    if((gd->bg_flags&1)||!(gd->bg_flags&4))return -EOPNOTSUPP;
    struct buffer_head bh={data};if(!ext4_inode_bitmap_csum_verify(sb,gd,&bh))return -EINVAL;
    unsigned bits=es->s_inodes_per_group,free=0,unused=ext4_itable_unused_count(sb,gd);
    uint64_t base=(uint64_t)group*bits;
    if(!bits||bits>32768||bits%8||unused>bits||base>=es->s_inodes_count)return -EINVAL;
    unsigned count=es->s_inodes_count-base<bits?es->s_inodes_count-base:bits;
    const unsigned char *bitmap=data;
    if(base+1<es->s_first_ino) {
        uint64_t lim=es->s_first_ino-1-base;
        unsigned check=lim<count?(unsigned)lim:count;
        for(unsigned i=0;i<check;i++) {
            if(!((bitmap[i/8]>>(i%8))&1))return -EINVAL;
        }
    }
    if(es->s_journal_inum>base && es->s_journal_inum<=base+count) {
        unsigned j=(unsigned)(es->s_journal_inum-base-1);
        if(!((bitmap[j/8]>>(j%8))&1))return -EINVAL;
    }
    unsigned unused_start=bits-unused;
    for(unsigned w_idx=0;w_idx<512;w_idx++) {
        uint64_t word;
        __builtin_memcpy(&word,bitmap+w_idx*8,8);
        unsigned lo=w_idx*64;
        if(lo>=count) {
            if(word!=~0ULL)return -EINVAL;
            continue;
        }
        unsigned wbits=(count-lo<64)?(count-lo):64;
        uint64_t count_mask=(wbits==64)?~0ULL:((1ULL<<wbits)-1);
        if(wbits<64 && ((word|count_mask)!=~0ULL))return -EINVAL;
        if(lo+wbits>unused_start) {
            unsigned u_off=(unused_start>lo)?(unused_start-lo):0;
            uint64_t unused_mask=count_mask&(~0ULL<<u_off);
            if(word&unused_mask)return -EINVAL;
        }
        free+=(unsigned)__builtin_popcountll((~word)&count_mask);
    }
    if(free!=ext4_free_inodes_count(sb,gd)||es->s_free_inodes_count<free||
       es->s_free_inodes_count>es->s_inodes_count)return -EINVAL;
    return 0;
}
int aluminos_ext4_inode_find(const void *super,size_t slen,uint64_t capacity,uint32_t group,
                             const void *descriptor,const void *bitmap,size_t length,uint32_t *number) {
    if(!number)return -EINVAL;
    struct ext4_super_block es;struct super_block sb;struct ext4_sb_info sbi;struct ext4_group_desc gd;
    int error=native_inode_pool(super,slen,capacity,group,descriptor,bitmap,length,&es,&sb,&sbi,&gd);if(error)return error;
    uint64_t base=(uint64_t)group*es.s_inodes_per_group;
    unsigned count=es.s_inodes_count-base<es.s_inodes_per_group?(unsigned)(es.s_inodes_count-base):es.s_inodes_per_group;
    const unsigned char *bytes=bitmap;
    for(unsigned w_idx=0;w_idx*64<count;w_idx++) {
        uint64_t word;
        __builtin_memcpy(&word,bytes+w_idx*8,8);
        unsigned wbits=(count-w_idx*64<64)?(count-w_idx*64):64;
        uint64_t mask=(wbits==64)?~0ULL:((1ULL<<wbits)-1);
        uint64_t inv=(~word)&mask;
        if(inv) {
            *number=(uint32_t)(base+w_idx*64+(unsigned)__builtin_ctzll(inv)+1);
            return 0;
        }
    }
    return -ENOSPC;
}
/* Only privately stage bitmap/counters. The caller must initialize this inode
 * and publish its directory entry in the SAME transaction. No I/O is hidden. */
static int native_inode_claim(void *super,size_t slen,uint64_t capacity,uint32_t number,
                              void *descriptor,size_t dlen,void *data,size_t length,int directory) {
    if(!super||!descriptor||!data||dlen!=64)return -EINVAL;
    struct ext4_super_block es;struct super_block sb;struct ext4_sb_info sbi;uint64_t blocks;
    int error=context(super,slen,capacity,&es,&sb,&sbi,&blocks);if(error)return error;
    if(number<es.s_first_ino||number>es.s_inodes_count||number==es.s_journal_inum)return -EINVAL;
    unsigned group=(number-1)/es.s_inodes_per_group,bit=(number-1)%es.s_inodes_per_group;
    struct ext4_group_desc gd;
    error=native_inode_pool(super,slen,capacity,group,descriptor,data,length,&es,&sb,&sbi,&gd);if(error)return error;
    if(((const unsigned char *)data)[bit/8]>>(bit%8)&1)return -EINVAL;
    if(!ext4_free_inodes_count(&sb,&gd)||!es.s_free_inodes_count)return -ENOSPC;
    union {uint32_t align[1024];unsigned char bytes[4096];} bitmap;
    __builtin_memcpy(bitmap.bytes,data,4096);
    if(directory&&ext4_used_dirs_count(&sb,&gd)>es.s_inodes_per_group-ext4_free_inodes_count(&sb,&gd))return -EINVAL;
    mb_set_bits(bitmap.bytes,bit,1);native_allocate_inode_count(&sb,&gd,bit+1);
    if(directory)native_allocate_directory_count(&sb,&gd);
    struct buffer_head bh={bitmap.bytes};ext4_inode_bitmap_csum_set(&sb,&gd,&bh);ext4_group_desc_csum_set(&sb,group,&gd);
    es.s_free_inodes_count--;es.s_checksum=ext4_superblock_csum(&es);
    __builtin_memcpy(super,&es,1024);__builtin_memcpy(descriptor,&gd,64);__builtin_memcpy(data,bitmap.bytes,4096);
    return 0;
}

int aluminos_ext4_inode_claim(void *s,size_t len,uint64_t capacity,uint32_t number,void *gd,size_t dlen,void *bitmap,size_t blen) {
    return native_inode_claim(s,len,capacity,number,gd,dlen,bitmap,blen,0);
}
int aluminos_ext4_directory_claim(void *s,size_t len,uint64_t capacity,uint32_t number,void *gd,size_t dlen,void *bitmap,size_t blen) {
    return native_inode_claim(s,len,capacity,number,gd,dlen,bitmap,blen,1);
}
/* Validate an initialized group inode bitmap once, select the first free inode
 * and stage its claim into private buffers in a single pass. */
int aluminos_ext4_inode_alloc_claim(void *super,size_t slen,uint64_t capacity,uint32_t group,
                                    void *descriptor,size_t dlen,void *data,size_t length,
                                    int directory,uint32_t *out_number) {
    if(!super||!descriptor||!data||!out_number||dlen!=64||(directory!=0&&directory!=1))return -EINVAL;
    struct ext4_super_block es;struct super_block sb;struct ext4_sb_info sbi;struct ext4_group_desc gd;
    int error=native_inode_pool(super,slen,capacity,group,descriptor,data,length,&es,&sb,&sbi,&gd);
    if(error)return error;
    uint64_t base=(uint64_t)group*es.s_inodes_per_group;
    unsigned count=es.s_inodes_count-base<es.s_inodes_per_group?(unsigned)(es.s_inodes_count-base):es.s_inodes_per_group;
    const unsigned char *bytes=data;
    uint32_t chosen=0;
    for(unsigned w_idx=0;w_idx*64<count;w_idx++) {
        uint64_t word;
        __builtin_memcpy(&word,bytes+w_idx*8,8);
        unsigned wbits=(count-w_idx*64<64)?(count-w_idx*64):64;
        uint64_t mask=(wbits==64)?~0ULL:((1ULL<<wbits)-1);
        uint64_t inv=(~word)&mask;
        if(inv) {
            chosen=(uint32_t)(base+w_idx*64+(unsigned)__builtin_ctzll(inv)+1);
            break;
        }
    }
    if(!chosen)return -ENOSPC;
    if(chosen<es.s_first_ino||chosen>es.s_inodes_count||chosen==es.s_journal_inum)return -EINVAL;
    unsigned bit=(chosen-1)%es.s_inodes_per_group;
    if(!ext4_free_inodes_count(&sb,&gd)||!es.s_free_inodes_count)return -ENOSPC;
    if(directory&&ext4_used_dirs_count(&sb,&gd)>es.s_inodes_per_group-ext4_free_inodes_count(&sb,&gd))return -EINVAL;
    union {uint32_t align[1024];unsigned char bytes[4096];} bitmap;
    __builtin_memcpy(bitmap.bytes,data,4096);
    mb_set_bits(bitmap.bytes,bit,1);native_allocate_inode_count(&sb,&gd,bit+1);
    if(directory)native_allocate_directory_count(&sb,&gd);
    struct buffer_head bh={bitmap.bytes};ext4_inode_bitmap_csum_set(&sb,&gd,&bh);ext4_group_desc_csum_set(&sb,group,&gd);
    es.s_free_inodes_count--;es.s_checksum=ext4_superblock_csum(&es);
    __builtin_memcpy(super,&es,1024);__builtin_memcpy(descriptor,&gd,64);__builtin_memcpy(data,bitmap.bytes,4096);
    *out_number=chosen;
    return 0;
}
int aluminos_ext4_directory_parent(void *s,size_t len,uint64_t capacity,uint32_t number,void *raw,size_t rlen,uint64_t seconds,uint32_t ns) {
    return native_inode_touch(s,len,capacity,number,raw,rlen,seconds,ns,0x4000,1,1,0);
}


int aluminos_ext4_extent_new_root(void *,size_t);
int aluminos_ext4_extent_insert(void *,size_t,uint32_t,uint64_t,uint32_t,uint32_t,uint64_t,uint32_t,int,int (*)(void *,uint64_t,uint32_t),void *);
/* Serialize a new regular inode or one-block directory into private memory.
 * The caller must
 * journal this output with its allocation bitmap and first directory name.
 * No old free-inode bytes, xattrs or stale ownership survive initialization. */
static int native_inode_new(const void *super,size_t slen,uint64_t capacity,uint32_t number,
                            void *data,size_t length,uint16_t mode,uint32_t uid,uint32_t gid,
                            uint32_t generation,uint64_t seconds,uint32_t ns,uint64_t physical,
                            int (*valid)(void *,uint64_t,uint32_t),void *owner,const void *target,size_t tlen) {
    if(!data||length!=256)return -EINVAL;
    int symlink=target!=NULL,directory=(mode&0xf000)==0x4000;
    if(symlink){if(!tlen||tlen>4095||(tlen>=60)!=(physical!=0))return -EINVAL;for(size_t i=0;i<tlen;i++)if(!((const unsigned char *)target)[i])return -EINVAL;}
    if((mode&0xf000)!=(symlink?0xa000:physical?0x4000:0x8000)||((mode&04000)||((mode&02000)&&!directory))||!generation||seconds>0x7fffffff||ns>=1000000000)return -EOPNOTSUPP;
    struct ext4_super_block es;struct super_block sb;struct ext4_sb_info sbi;uint64_t blocks;
    int error=context(super,slen,capacity,&es,&sb,&sbi,&blocks);if(error)return error;
    if(number<es.s_first_ino||number>es.s_inodes_count||number==es.s_journal_inum)return -EINVAL;
    unsigned extra=32;
    if(es.s_min_extra_isize>extra)extra=es.s_min_extra_isize;
    if(es.s_want_extra_isize>extra)extra=es.s_want_extra_isize;
    if(extra>128||extra%4)return -EOPNOTSUPP;
    union {struct ext4_inode raw;unsigned char bytes[256];} storage;
    __builtin_memset(storage.bytes,0,sizeof(storage.bytes));
    struct ext4_inode *raw=&storage.raw;
    native_inode_identity(raw,mode,uid,gid,generation);
    raw->i_extra_isize=cpu_to_le16(extra);
    raw->i_flags=cpu_to_le32(0x80000U);
    raw->i_atime=raw->i_ctime=raw->i_mtime=raw->i_crtime=cpu_to_le32((uint32_t)seconds);
    raw->i_atime_extra=raw->i_ctime_extra=raw->i_mtime_extra=raw->i_crtime_extra=cpu_to_le32(ns<<2);
    struct inode inode={.i_sb=&sb,.i_nlink=directory?2:1};
    native_inode_links_set(raw,&inode);ext4_isize_set(raw,0);
    error=aluminos_ext4_extent_new_root(raw->i_block,60);if(error)return error;
    struct ext4_inode_info ei={.i_csum_seed=ext4_chksum(sbi.s_csum_seed,&number,4),.i_extra_isize=extra};
    ei.i_csum_seed=ext4_chksum(ei.i_csum_seed,&raw->i_generation,4);
    if(physical){
        if(!valid||physical>=blocks)return -EINVAL;
        error=aluminos_ext4_extent_insert(raw->i_block,60,0,0xffffffffU,ei.i_csum_seed,0,physical,1,0,valid,owner);if(error)return error;
        ei.vfs_inode=(struct inode){.i_sb=&sb,.i_blocks=8,.i_blkbits=12,.native_flags=raw->i_flags};
        error=ext4_inode_blocks_set(raw,&ei);if(error)return error;
        ext4_isize_set(raw,4096);
    }
    if(symlink){
        ext4_isize_set(raw,tlen);
        if(!physical){__builtin_memset(raw->i_block,0,60);native_symlink_copy(raw->i_block,target,tlen);raw->i_flags=0;}
    }
    ext4_inode_csum_set(&inode,raw,&ei);
    __builtin_memcpy(data,storage.bytes,256);return 0;
}

int aluminos_ext4_inode_new(const void *s,size_t len,uint64_t capacity,uint32_t number,void *raw,size_t rlen,uint16_t mode,uint32_t uid,uint32_t gid,uint32_t generation,uint64_t seconds,uint32_t ns) {
    return native_inode_new(s,len,capacity,number,raw,rlen,mode,uid,gid,generation,seconds,ns,0,NULL,NULL,NULL,0);
}
int aluminos_ext4_directory_inode(const void *s,size_t len,uint64_t capacity,uint32_t number,void *raw,size_t rlen,uint16_t mode,uint32_t uid,uint32_t gid,uint32_t generation,uint64_t seconds,uint32_t ns,uint64_t physical,int (*valid)(void *,uint64_t,uint32_t),void *owner) {
    if(!physical)return -EINVAL;
    return native_inode_new(s,len,capacity,number,raw,rlen,mode,uid,gid,generation,seconds,ns,physical,valid,owner,NULL,0);
}

int aluminos_ext4_directory_grow(const void *s,size_t len,uint64_t capacity,uint32_t number,void *raw,size_t rlen,const void *root,uint64_t size,uint32_t allocated,uint64_t seconds,uint32_t ns,int (*valid)(void *,uint64_t,uint32_t),void *owner) {
    if(size%4096||!allocated)return -EINVAL;
    return native_inode_resize(s,len,capacity,number,raw,rlen,root,size,allocated,64,seconds,ns,valid,owner,1,0,0x4000);
}

int aluminos_ext4_symlink_inode(const void *s,size_t len,uint64_t capacity,uint32_t number,void *raw,size_t rlen,uint32_t uid,uint32_t gid,uint32_t generation,uint64_t seconds,uint32_t ns,const void *target,size_t tlen,uint64_t physical,int (*valid)(void *,uint64_t,uint32_t),void *owner) {
    if(!target)return -EINVAL;
    return native_inode_new(s,len,capacity,number,raw,rlen,0xa1ff,uid,gid,generation,seconds,ns,physical,valid,owner,target,tlen);
}
/* Readlink admission: encrypted, inline-data and xattr-backed links are not
 * interpreted as ordinary inline strings or extents. No I/O occurs here. */
int aluminos_ext4_symlink_view(const void *s,size_t len,uint64_t capacity,uint32_t number,const void *data,size_t rlen,int (*valid)(void *,uint64_t,uint32_t),void *owner,uint64_t *physical) {
    if(!physical||!valid)return -EINVAL;
    uint64_t view[2];int error=aluminos_ext4_inode_view(s,len,capacity,number,data,rlen,view);if(error)return error;
    struct ext4_inode raw;__builtin_memcpy(&raw,data,sizeof(raw));
    if((raw.i_mode&0xf000)!=0xa000||!view[1]||view[1]>4095||raw.i_file_acl_lo||raw.osd2.linux2.l_i_file_acl_high||raw.i_blocks_high)return -EOPNOTSUPP;
    if(!raw.i_blocks_lo){
        if(raw.i_flags||view[1]>=60)return -EOPNOTSUPP;
        const unsigned char *p=(const void *)raw.i_block;
        for(size_t i=0;i<view[1];i++)if(!p[i])return -EINVAL;
        if(p[view[1]])return -EINVAL;
        *physical=0;return 0;
    }
    if(raw.i_flags!=0x80000||raw.i_blocks_lo!=8||view[1]<60)return -EOPNOTSUPP;
    uint32_t info[2];unsigned char root[60];uint64_t out[3];
    error=aluminos_ext4_inode_tree(s,len,capacity,number,data,rlen,info,root);if(error)return error;
    error=aluminos_ext4_extent_step(root,60,0,0,0,0,info[0],valid,owner,out);
    if(error!=1)return error<0?error:-EINVAL;
    error=aluminos_ext4_extent_limit(root,60,1);if(error)return error;
    *physical=out[0];return 0;
}

/* Last-link symlink retirement after the native owner staged its exact block
 * release. Never dereference the target; short links have no data allocation. */
int aluminos_ext4_symlink_retire(const void *s,size_t len,uint64_t capacity,uint32_t number,void *data,size_t length,uint32_t released,uint64_t seconds,uint32_t ns,int (*valid)(void *,uint64_t,uint32_t),void *owner) {
    uint64_t physical;int error=aluminos_ext4_symlink_view(s,len,capacity,number,data,length,valid,owner,&physical);if(error)return error;
    if(released!=(physical?1U:0U))return -EINVAL;
    union {struct ext4_inode raw;unsigned char bytes[256];} storage;__builtin_memcpy(storage.bytes,data,256);
    struct ext4_inode *raw=&storage.raw;
    if(raw->i_links_count!=1)return -EINVAL;
    error=native_inode_touch(s,len,capacity,number,storage.bytes,256,seconds,ns,0xa000,0,0,0);if(error)return error;
    struct ext4_super_block es;struct super_block sb;struct ext4_sb_info sbi;uint64_t blocks;
    error=context(s,len,capacity,&es,&sb,&sbi,&blocks);if(error)return error;
    if(number<es.s_first_ino||number==es.s_journal_inum)return -EINVAL;
    if(seconds<=es.s_inodes_count)return -EOPNOTSUPP;
    struct ext4_inode_info ei={.i_csum_seed=ext4_chksum(sbi.s_csum_seed,&number,4),.i_dtime=(uint32_t)seconds,.i_extra_isize=raw->i_extra_isize,
        .vfs_inode={.i_sb=&sb,.i_nlink=0,.i_blocks=0,.i_blkbits=12,.native_flags=raw->i_flags}};
    ei.i_csum_seed=ext4_chksum(ei.i_csum_seed,&raw->i_generation,4);
    ext4_isize_set(raw,0);error=ext4_inode_blocks_set(raw,&ei);if(error)return error;
    if(physical){error=aluminos_ext4_extent_new_root(raw->i_block,60);if(error)return error;}else{__builtin_memset(raw->i_block,0,60);}
    native_inode_links_set(raw,&ei.vfs_inode);native_inode_dtime_set(raw,&ei);ext4_inode_csum_set(&ei.vfs_inode,raw,&ei);
    __builtin_memcpy(data,storage.bytes,256);return 0;
}

int aluminos_ext4_directory_shrink(const void *s,size_t len,uint64_t capacity,uint32_t number,void *raw,size_t rlen,const void *root,uint64_t size,uint32_t released,uint64_t seconds,uint32_t ns,int (*valid)(void *,uint64_t,uint32_t),void *owner) {
    if(size)return -EINVAL;
    return native_inode_resize(s,len,capacity,number,raw,rlen,root,size,released,0,seconds,ns,valid,owner,0,0,0x4000);
}
int aluminos_ext4_directory_parent_remove(const void *s,size_t len,uint64_t capacity,uint32_t number,void *raw,size_t rlen,uint64_t seconds,uint32_t ns) {
    if(!raw||rlen!=256)return -EINVAL;
    uint16_t links;__builtin_memcpy(&links,(unsigned char *)raw+26,2);
    if(links<3)return -EINVAL;
    return native_inode_touch(s,len,capacity,number,raw,rlen,seconds,ns,0x4000,1,-1,0);
}

/* Native stat snapshot; validation is independent of namespace link count so
 * retained open orphans report nlink=0 without becoming openable by path. */
int aluminos_ext4_inode_stat(const void *super,size_t slen,uint64_t capacity,uint32_t number,const void *data,size_t length,uint64_t output[16]) {
    if(!output)return -EINVAL;
    int error=aluminos_ext4_inode(super,slen,capacity,number,data,length);if(error)return error;
    struct ext4_super_block es;struct super_block sb;struct ext4_sb_info sbi;uint64_t blocks;
    error=context(super,slen,capacity,&es,&sb,&sbi,&blocks);if(error)return error;
    struct ext4_inode raw;__builtin_memcpy(&raw,data,sizeof(raw));
    struct ext4_inode_info ei={.i_extra_isize=raw.i_extra_isize,.vfs_inode={.i_sb=&sb,.i_blkbits=12,.native_flags=raw.i_flags}};
    uint32_t uid,gid;native_inode_owners(&raw,&uid,&gid);
    uint64_t values[16]={raw.i_mode,uid,gid,raw.i_links_count,raw.i_size_lo|((uint64_t)raw.i_size_high<<32),ext4_inode_blocks(&raw,&ei),raw.i_generation};
    struct timespec64 times[4]={
        ext4_decode_extra_time(raw.i_atime,EXT4_FITS_IN_INODE(&raw,&ei,i_atime_extra)?raw.i_atime_extra:0),
        ext4_decode_extra_time(raw.i_mtime,EXT4_FITS_IN_INODE(&raw,&ei,i_mtime_extra)?raw.i_mtime_extra:0),
        ext4_decode_extra_time(raw.i_ctime,EXT4_FITS_IN_INODE(&raw,&ei,i_ctime_extra)?raw.i_ctime_extra:0),{0}};
    values[15]=EXT4_FITS_IN_INODE(&raw,&ei,i_crtime);
    if(values[15])times[3]=ext4_decode_extra_time(raw.i_crtime,EXT4_FITS_IN_INODE(&raw,&ei,i_crtime_extra)?raw.i_crtime_extra:0);
    for(unsigned i=0;i<4;i++){if(times[i].tv_nsec<0||times[i].tv_nsec>=1000000000)return -EINVAL;values[7+i*2]=(uint64_t)times[i].tv_sec;values[8+i*2]=(uint64_t)times[i].tv_nsec;}
    __builtin_memcpy(output,values,sizeof(values));return 0;
}

/* One validated live-inode snapshot. Inputs remain caller-owned and unchanged
 * for this call. Standalone stat/view/tree entry points retain their checks.
 * Publish all outputs only after validation, including namespace liveness. */
int aluminos_ext4_inode_snapshot(const void *super,size_t slen,uint64_t capacity,
                                uint32_t number,const void *data,size_t length,
                                uint64_t metadata[16],uint32_t tree[2],unsigned char root[60]) {
    if(!metadata||!tree||!root)return -EINVAL;
    uint64_t values[16];
    int error=aluminos_ext4_inode_stat(super,slen,capacity,number,data,length,values);
    if(error)return error;
    struct ext4_inode raw;__builtin_memcpy(&raw,data,sizeof(raw));
    if(!raw.i_links_count||raw.i_dtime)return -EINVAL;
    /* stat already checked this exact superblock, inode checksum and number. */
    struct ext4_super_block es;__builtin_memcpy(&es,super,sizeof(es));
    uint32_t seed=ext4_chksum(~0U,es.s_uuid,16);
    seed=ext4_chksum(seed,&number,4);
    uint32_t shape[2]={ext4_chksum(seed,&raw.i_generation,4),raw.i_flags};
    __builtin_memcpy(metadata,values,sizeof(values));
    __builtin_memcpy(tree,shape,sizeof(shape));
    __builtin_memcpy(root,raw.i_block,60);
    return 0;
}
