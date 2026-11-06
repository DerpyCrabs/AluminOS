/* SPDX-License-Identifier: GPL-2.0-only */
#include "disk_adapter.h"
typedef uint64_t ext4_fsblk_t;
typedef uint32_t ext4_lblk_t;
#define le32_to_cpu(x) (x)
#define le16_to_cpu(x) (x)
typedef int (*valid_range)(void *,uint64_t,uint32_t);
struct inode { unsigned root_depth; valid_range valid; void *owner; };
static uint16_t ext_depth(struct inode *inode) { return inode->root_depth; }
static int ext4_inode_block_valid(struct inode *inode, uint64_t block, unsigned count) {
    return inode->valid(inode->owner,block,count);
}
#include "extent_functions.h"
/* One verified node step, allowing the native I/O owner to fetch each child
 * asynchronously. No disk read is hidden inside this function. The owner must
 * provide an admitted inode root/seed and a metadata-aware range validator.
 * Returns hole=0, written=1, child=2, unwritten=3; negative means corruption.
 * output={physical block, logical start, extent length}; for a child, the
 * third value is the next sibling logical boundary (exclusive). */
int aluminos_ext4_extent_step(const void *bytes,size_t size,unsigned root_depth,
                             unsigned depth,uint32_t parent_start,uint32_t logical,
                             uint32_t checksum_seed,valid_range valid,void *owner,
                             uint64_t output[3]) {
    if (!bytes || !output || !valid || root_depth>5 || depth>root_depth
        || size!=(depth==root_depth ? 60U : 4096U)) return -EINVAL;
    union { uint64_t align; unsigned char bytes[4096]; } storage;
    __builtin_memcpy(storage.bytes,bytes,size);
    struct ext4_extent_header *h=(void *)storage.bytes;
    unsigned limit=(size-12)/12;
    if (h->eh_magic!=0xf30a || h->eh_depth!=depth || !h->eh_max
        || h->eh_max>limit || h->eh_entries>h->eh_max || (depth && !h->eh_entries)) return -EINVAL;
    if (depth!=root_depth) {
        size_t offset=12+12*h->eh_max;
        uint32_t checksum; __builtin_memcpy(&checksum,storage.bytes+offset,4);
        if (ext4_chksum(checksum_seed,storage.bytes,offset)!=checksum) return -EINVAL;
    }
    struct inode inode={root_depth,valid,owner};
    ext4_fsblk_t bad=0;
    if (!ext4_valid_extent_entries(&inode,h,parent_start,&bad,depth)) return -EINVAL;
    struct ext4_ext_path path={.p_hdr=h};
    uint64_t result[3]={0,0,0}; int kind=0;
    if (depth) {
        ext4_ext_binsearch_idx(&inode,&path,logical);
        result[0]=ext4_idx_pblock(path.p_idx); result[1]=path.p_idx->ei_block;
        result[2]=(path.p_idx+1 < EXT_FIRST_INDEX(h)+h->eh_entries) ? (uint64_t)path.p_idx[1].ei_block : (1ULL<<32);
        kind=2;
    } else {
        ext4_ext_binsearch(&inode,&path,logical);
        if (path.p_ext) {
            uint32_t start=path.p_ext->ee_block;
            unsigned length=ext4_ext_get_actual_len(path.p_ext);
            if (logical>=start && logical-start<length) {
                result[0]=ext4_ext_pblock(path.p_ext)+(logical-start);
                result[1]=start; result[2]=length;
                kind=ext4_ext_is_unwritten(path.p_ext)?3:1;
            }
        }
    }
    __builtin_memcpy(output,result,sizeof(result));
    return kind;
}

/* Parent upper boundary validation. Required when walking every journal range:
 * a leaf must not cover the next sibling and hide an unvisited tree branch. */
int aluminos_ext4_extent_limit(const void *bytes,size_t size,uint64_t limit) {
    if (!bytes || (size!=60 && size!=4096) || !limit || limit>(1ULL<<32)) return -EINVAL;
    union { uint64_t align; unsigned char bytes[4096]; } storage;
    __builtin_memcpy(storage.bytes,bytes,size);
    struct ext4_extent_header *h=(void *)storage.bytes;
    if (h->eh_entries>(size-12)/12) return -EINVAL;
    for (unsigned i=0;i<h->eh_entries;i++) {
        if (h->eh_depth) {
            if ((uint64_t)EXT_FIRST_INDEX(h)[i].ei_block>=limit) return -EINVAL;
        } else {
            struct ext4_extent *extent=EXT_FIRST_EXTENT(h)+i;
            if ((uint64_t)extent->ee_block+ext4_ext_get_actual_len(extent)>limit) return -EINVAL;
        }
    }
    return 0;
}
