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
/* Leaf lookup only, not htree admission. All entries are validated before a
 * match is published; a good first entry cannot hide corruption later on. */
int aluminos_ext4_directory_find(const void *data,size_t length,u32 seed,u32 inodes,u32 flags,const void *name,size_t name_len,u32 *result)
{
    if(!data||length!=4096||!name||!name_len||name_len>255||!result||!inodes)return -EINVAL;
    if(flags&(0x1000|0x800|0x40000000|0x10000000))return -EOPNOTSUPP;
    const unsigned char *wanted=name;
    for(size_t i=0;i<name_len;i++)if(!wanted[i]||wanted[i]=='/')return -EINVAL;
    union {uint64_t align;unsigned char bytes[4096];} copy;
    __builtin_memcpy(copy.bytes,data,4096);
    struct ext4_super_block es={inodes};struct ext4_sb_info info={&es};
    struct super_block sb={4096,&info};struct inode dir={&sb,{seed},flags};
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
