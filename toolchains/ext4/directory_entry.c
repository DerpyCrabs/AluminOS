/* SPDX-License-Identifier: GPL-2.0-only */
#include "directory_adapter.h"
#pragma GCC diagnostic push
#pragma GCC diagnostic ignored "-Wsign-compare"
#pragma GCC diagnostic ignored "-Wunused-parameter"
#pragma GCC diagnostic ignored "-Wunused-but-set-variable"
#include "directory_functions.h"
#pragma GCC diagnostic pop
_Static_assert(offsetof(struct ext4_dir_entry_2,name)==8,"directory name layout");
_Static_assert(sizeof(struct ext4_dir_entry_tail)==12,"directory tail layout");
/* Build a private first directory block; allocation, link counts and the
 * parent entry must be committed atomically by the native transaction owner. */
int aluminos_ext4_directory_new(void *data,size_t length,u32 seed,u32 inodes,u32 number,u32 parent)
{
    if(!data||length!=4096||!inodes||!number||number>inodes||!parent||parent>inodes)return -EINVAL;
    union {uint64_t align;unsigned char bytes[4096];} copy;
    __builtin_memset(copy.bytes,0,sizeof(copy.bytes));
    struct ext4_super_block es={inodes};struct ext4_sb_info info={&es};
    struct super_block sb={4096,&info};
    struct inode dir={.i_sb=&sb,.native={seed},.i_ino=number,.i_mode=S_IFDIR};
    struct buffer_head bh={(char *)copy.bytes,0};
    native_init_dirblock(&dir,&bh,parent);
    ext4_dirblock_csum_set(&dir,&bh);
    if(!ext4_dirblock_csum_verify(&dir,&bh))return -EINVAL;
    __builtin_memcpy(data,copy.bytes,4096);return 0;
}
/* Blank extension leaf, without dot entries; initialized before publication. */
int aluminos_ext4_directory_empty(void *data,size_t length,u32 seed)
{
    if(!data||length!=4096)return -EINVAL;
    union {uint64_t align;unsigned char bytes[4096];} copy;
    __builtin_memset(copy.bytes,0,sizeof(copy.bytes));
    struct ext4_super_block es={0};struct ext4_sb_info info={&es};
    struct super_block sb={4096,&info};struct inode dir={.i_sb=&sb,.native={seed}};
    struct buffer_head bh={(char *)copy.bytes,0};
    native_empty_dirblock(&bh);ext4_dirblock_csum_set(&dir,&bh);
    __builtin_memcpy(data,copy.bytes,4096);return 0;
}
static int native_dx_csum_verify(const unsigned char *bytes,u32 seed,unsigned count_offset,unsigned limit,unsigned count)
{
    if(!count||count>limit)return 0;
    unsigned tail_offset=count_offset+limit*8u;
    if(tail_offset+8u>4096u)return 0;
    u32 stored=0;
    unsigned char tail[8]={0};
    /* Linux make_indexed_dir preserves prior dir_entry_tail bytes in dt_reserved
     * and ext4_dx_csum hashes dt_reserved verbatim with only dt_checksum zeroed. */
    __builtin_memcpy(tail,bytes+tail_offset,4);
    __builtin_memcpy(&stored,bytes+tail_offset+4,4);
    u32 csum=ext4_chksum(seed,bytes,count_offset+count*8u);
    csum=ext4_chksum(csum,tail,8);
    return csum==stored;
}

/* Classify an EXT4_INDEX_FL (htree) block:
 *   1 = valid checksummed dx_root (contains only "." and "..")
 *   2 = valid checksummed dx_node (internal hash index, zero dirents)
 *   0 = ordinary leaf block (validated via ext4_dirblock_csum_verify)
 *  -1 = malformed index block
 */
static int native_classify_dx_block(const unsigned char *bytes,u32 seed,u32 inodes)
{
    const struct ext4_dir_entry_2 *de0=(const void *)bytes;
    unsigned len0=ext4_rec_len_from_disk(de0->rec_len,4096);
    if(de0->inode==0&&len0==4096u&&de0->name_len==0&&de0->file_type==0){
        uint16_t limit=0,count=0;
        __builtin_memcpy(&limit,bytes+8,2);
        __builtin_memcpy(&count,bytes+10,2);
        return native_dx_csum_verify(bytes,seed,8u,limit,count)?2:-1;
    }
    if(len0==12u&&de0->inode&&de0->inode<=inodes&&de0->name_len==1&&de0->file_type==EXT4_FT_DIR&&de0->name[0]=='.'){
        const struct ext4_dir_entry_2 *de1=(const void *)(bytes+12);
        unsigned len1=ext4_rec_len_from_disk(de1->rec_len,4096);
        if(len1==4084u&&de1->inode&&de1->inode<=inodes&&de1->name_len==2&&de1->file_type==EXT4_FT_DIR&&de1->name[0]=='.'&&de1->name[1]=='.'){
            u32 reserved_zero=0;
            __builtin_memcpy(&reserved_zero,bytes+24,4);
            unsigned info_len=bytes[29];
            unsigned indirect_levels=bytes[30];
            if(reserved_zero!=0||info_len!=8u||indirect_levels>3u)return -1;
            uint16_t limit=0,count=0;
            __builtin_memcpy(&limit,bytes+32,2);
            __builtin_memcpy(&count,bytes+34,2);
            return native_dx_csum_verify(bytes,seed,32u,limit,count)?1:-1;
        }
    }
    return 0;
}

/* Leaf lookup with read-only EXT4_INDEX_FL (htree) linear fallback. All entries
 * are validated before a match is published; a good first entry cannot hide
 * corruption later on. */
int aluminos_ext4_directory_find(const void *data,size_t length,u32 seed,u32 inodes,u32 flags,const void *name,size_t name_len,u32 *result)
{
    if(!data||length!=4096||!name||!name_len||name_len>255||!result||!inodes)return -EINVAL;
    if(flags&(0x800|0x40000000|0x10000000))return -EOPNOTSUPP;
    const unsigned char *wanted=name;
    for(size_t i=0;i<name_len;i++)if(!wanted[i]||wanted[i]=='/')return -EINVAL;
    union {uint64_t align;unsigned char bytes[4096];} copy;
    __builtin_memcpy(copy.bytes,data,4096);
    if(flags&0x1000){
        int dx=native_classify_dx_block(copy.bytes,seed,inodes);
        if(dx<0)return -EINVAL;
        if(dx==2)return -ENOENT;
        if(dx==1){
            const struct ext4_dir_entry_2 *de0=(const void *)copy.bytes;
            const struct ext4_dir_entry_2 *de1=(const void *)(copy.bytes+12);
            if(name_len==1&&wanted[0]=='.'){*result=de0->inode;return 0;}
            if(name_len==2&&wanted[0]=='.'&&wanted[1]=='.'){*result=de1->inode;return 0;}
            return -ENOENT;
        }
    }
    struct ext4_super_block es={inodes};struct ext4_sb_info info={&es};
    struct super_block sb={4096,&info};struct inode dir={.i_sb=&sb,.native={seed},.flags=flags};
    struct buffer_head bh={(char *)copy.bytes,0};
    if(!ext4_dirblock_csum_verify(&dir,&bh))return -EINVAL;
    unsigned offset=0;u32 found=0;
    while(offset<4084){
        if(4084-offset<8)return -EINVAL;
        struct ext4_dir_entry_2 *de=(void *)(copy.bytes+offset);
        if(__ext4_check_dir_entry(__func__,__LINE__,&dir,NULL,de,&bh,bh.b_data,4084,offset))return -EINVAL;
        unsigned len=ext4_rec_len_from_disk(de->rec_len,4096);
        if(de->inode){
            if(!de->name_len||de->file_type>=8)return -EINVAL;
            bool equal=de->name_len==name_len;
            for(unsigned i=0;i<de->name_len;i++){
                if(!de->name[i]||de->name[i]=='/')return -EINVAL;
                if(i<name_len && (unsigned char)de->name[i]!=wanted[i])equal=false;
            }
            if(equal){if(found)return -EINVAL;found=de->inode;}
        }
        offset+=len;
    }
    if(offset!=4084)return -EINVAL;
    if(!found)return -2;
    *result=found;return 0;
}

/* Staged leaf mutation only. The native transaction owner must validate target
 * inode identity/type, check the rest of the directory for duplicates, and
 * journal parent/target inode updates together with this block. No I/O here. */
int aluminos_ext4_directory_change(void *data,size_t length,u32 seed,u32 inodes,u32 flags,
                                  const void *name,size_t name_len,u32 number,uint16_t mode,int insert)
{
    if(!data||length!=4096||!name||!name_len||name_len>255||!number||number>inodes||(insert!=0&&insert!=1))return -EINVAL;
    if(flags&0x1000)return -EOPNOTSUPP;
    const unsigned char *n=name;
    if((name_len==1&&n[0]=='.')||(name_len==2&&n[0]=='.'&&n[1]=='.'))return -EINVAL;
    if((mode&S_IFMT)!=S_IFREG&&(mode&S_IFMT)!=S_IFDIR&&(mode&S_IFMT)!=S_IFLNK)return -EOPNOTSUPP;
    u32 found=0;int error=aluminos_ext4_directory_find(data,length,seed,inodes,flags,name,name_len,&found);
    if(error!=0&&error!=-ENOENT)return error;
    if(insert&&error==0)return -17;
    if(!insert&&(error||found!=number))return error?error:-EINVAL;
    union {uint64_t align;unsigned char bytes[4096];} copy;
    __builtin_memcpy(copy.bytes,data,4096);
    struct ext4_super_block es={inodes};struct ext4_sb_info info={&es};struct super_block sb={4096,&info};
    struct inode dir={.i_sb=&sb,.native={seed},.flags=flags},target={.i_sb=&sb,.i_ino=number,.i_mode=mode};
    struct buffer_head bh={(char *)copy.bytes,0};struct ext4_dir_entry_2 *de;
    struct ext4_filename fname={.name=name,.length=name_len};
    if(insert) {
        error=ext4_find_dest_de(&dir,&bh,copy.bytes,4084,&fname,&de);if(error)return error;
        ext4_insert_dentry(&dir,&target,de,4096,&fname);
    }else{
        de=(void *)copy.bytes;
        while((char *)de<(char *)copy.bytes+4084) {
            if(de->inode==number&&de->name_len==name_len&&!__builtin_memcmp(de->name,name,name_len))break;
            de=ext4_next_entry(de,4096);
        }
        if((char *)de>=(char *)copy.bytes+4084)return -EINVAL;
        if(de->file_type!=ext4_type_by_mode[(mode&S_IFMT)>>S_SHIFT])return -EINVAL;
        error=ext4_generic_delete_entry(&dir,de,&bh,copy.bytes,4096,12);if(error)return error;
    }
    ext4_dirblock_csum_set(&dir,&bh);
    found=0;error=aluminos_ext4_directory_find(copy.bytes,4096,seed,inodes,flags,name,name_len,&found);
    if(insert?(error||found!=number):(error!=-ENOENT))return -EINVAL;
    __builtin_memcpy(data,copy.bytes,4096);return 0;
}

/* Verify every block before rmdir. Dot entries occur only at the start of the
 * first block; the owner checks all subsequent blocks before any mutation. */
int aluminos_ext4_directory_is_empty(const void *data,size_t length,u32 seed,u32 inodes,u32 flags,u32 number,u32 parent,int first)
{
    if(!number||!parent||number>inodes||parent>inodes||(first!=0&&first!=1))return -EINVAL;
    if(flags&0x1000)return -EOPNOTSUPP;
    u32 found=0;int error=aluminos_ext4_directory_find(data,length,seed,inodes,flags,".",1,&found);
    if(error&&error!=-ENOENT)return error;
    if(first?(error||found!=number):!error)return -EINVAL;
    union {uint64_t align;unsigned char bytes[4096];} copy;__builtin_memcpy(copy.bytes,data,4096);
    struct ext4_super_block es={inodes};struct ext4_sb_info info={&es};struct super_block sb={4096,&info};
    struct inode dir={.i_sb=&sb,.native={seed},.i_ino=number,.flags=flags};struct buffer_head bh={(char *)copy.bytes,0};
    unsigned offset=0;
    if(first){
        int header=native_empty_header(&dir,&bh);if(header<0)return header;offset=header;
        struct ext4_dir_entry_2 *dot=(void *)copy.bytes,*up=ext4_next_entry(dot,4096);
        if(up->inode!=parent||dot->file_type!=EXT4_FT_DIR||up->file_type!=EXT4_FT_DIR)return -EINVAL;
    }
    while(offset<4084){struct ext4_dir_entry_2 *de=(void *)(copy.bytes+offset);if(de->inode)return -39;offset+=ext4_rec_len_from_disk(de->rec_len,4096);}
    return offset==4084?0:-EINVAL;
}

/* Parent rewrite uses Linux rename's dirent update after full leaf validation. */
int aluminos_ext4_directory_reparent(void *data,size_t length,u32 seed,u32 inodes,u32 flags,u32 number,u32 old_parent,u32 new_parent)
{
    if(!new_parent||new_parent>inodes||new_parent==number)return -EINVAL;
    int error=aluminos_ext4_directory_is_empty(data,length,seed,inodes,flags,number,old_parent,1);
    if(error&&error!=-39)return error;
    union {uint64_t align;unsigned char bytes[4096];} copy;__builtin_memcpy(copy.bytes,data,4096);
    struct ext4_super_block es={inodes};struct ext4_sb_info info={&es};struct super_block sb={4096,&info};
    struct inode dir={.i_sb=&sb,.native={seed},.i_ino=number,.flags=flags};struct buffer_head bh={(char *)copy.bytes,0};
    native_reparent(ext4_next_entry((void *)copy.bytes,4096),new_parent);ext4_dirblock_csum_set(&dir,&bh);
    __builtin_memcpy(data,copy.bytes,4096);return 0;
}

/* Bounded readdir over a fully checked linear leaf. The callback borrows each
 * name only for the duration of the call; output cursors are record boundaries. */
int aluminos_ext4_directory_entries(const void *data,size_t length,u32 seed,u32 inodes,u32 flags,u32 start,
                                   int (*emit)(void *,u32,unsigned,const void *,unsigned),void *owner,u32 *next)
{
    if(!emit||!owner||!next||start>=4084)return -EINVAL;
    u32 found=0;int error=aluminos_ext4_directory_find(data,length,seed,inodes,flags,".",1,&found);
    if(error&&error!=-ENOENT)return error;
    union {uint64_t align;unsigned char bytes[4096];} copy;__builtin_memcpy(copy.bytes,data,4096);
    if(flags&0x1000){
        int dx=native_classify_dx_block(copy.bytes,seed,inodes);
        if(dx<0)return -EINVAL;
        if(dx==2){
            if(start!=0)return -EINVAL;
            *next=4096;return 0;
        }
        if(dx==1){
            if(start!=0&&start!=12)return -EINVAL;
            const struct ext4_dir_entry_2 *de0=(const void *)copy.bytes;
            const struct ext4_dir_entry_2 *de1=(const void *)(copy.bytes+12);
            if(start==0){
                error=emit(owner,de0->inode,de0->file_type,de0->name,de0->name_len);
                if(error)return error;
            }
            error=emit(owner,de1->inode,de1->file_type,de1->name,de1->name_len);
            if(error)return error;
            *next=4096;return 0;
        }
    }
    unsigned offset=0,count=0;
    while(offset<start){struct ext4_dir_entry_2 *de=(void *)(copy.bytes+offset);offset+=ext4_rec_len_from_disk(de->rec_len,4096);}
    if(offset!=start)return -EINVAL;
    while(offset<4084&&count<32){
        struct ext4_dir_entry_2 *de=(void *)(copy.bytes+offset);
        if(de->inode){error=emit(owner,de->inode,de->file_type,de->name,de->name_len);if(error)return error;count++;}
        offset+=ext4_rec_len_from_disk(de->rec_len,4096);
    }
    *next=offset==4084?4096:offset;return 0;
}
