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
#define cpu_to_le16(x) (x)
#define EXT_UNWRITTEN_MAX_LEN (EXT_INIT_MAX_LEN-1)
#define le16_add_cpu(p,n) (*(p)+=(n))
#define memmove __builtin_memmove
#define memset __builtin_memset
#define EXT4_EXT_MAGIC 0xf30a
#define EXT_MAX_INDEX(h) (EXT_FIRST_INDEX(h)+(h)->eh_max-1)
#define BUG_ON(x) do {if(x)__builtin_trap();} while(0)
#define WARN_ON(x) BUG_ON(x)
#define EXT4_ERROR_INODE(inode,...) __builtin_trap()
#define EFSCORRUPTED EINVAL
#define unlikely(x) (x)
#pragma GCC diagnostic push
#pragma GCC diagnostic ignored "-Wunused-parameter"
#include "extent_functions.h"
#pragma GCC diagnostic pop
/* One verified node step, allowing the native I/O owner to fetch each child
 * asynchronously. No disk read is hidden inside this function. The owner must
 * provide an admitted inode root/seed and a metadata-aware range validator.
 * Returns hole=0, written=1, child=2, unwritten=3; negative means corruption.
 * output={physical block, logical start, extent length}; for a child, the
 * third value is the next sibling logical boundary (exclusive). For a hole,
 * output={0, logical, next extent boundary (exclusive)}. */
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
        if (!kind) {
            /* Bound a hole by its next initialized or unwritten extent.
             * The owner also applies the enclosing index boundary. */
            result[1]=logical;result[2]=(1ULL<<32);
            for (unsigned i=0;i<h->eh_entries;i++) {
                struct ext4_extent *ex=EXT_FIRST_EXTENT(h)+i;
                if (ex->ee_block>logical) {result[2]=ex->ee_block;break;}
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

/* Insert into an already admitted, exclusively owned leaf. Full leaves that
 * cannot merge require the owner's split/grow operation; no partial mutation
 * is published. Parent boundary changes likewise require the whole path. */
int aluminos_ext4_extent_insert(void *bytes,size_t size,uint32_t parent,
                               uint64_t limit,uint32_t seed,uint32_t logical,
                               uint64_t physical,uint32_t count,int unwritten,
                               valid_range valid,void *owner) {
    if(!bytes||!valid||(size!=60&&size!=4096)||!count||count>32768||
       (unwritten!=0&&unwritten!=1)||(unwritten&&count==32768)||
       physical>=(1ULL<<48)||count>(1ULL<<48)-physical||
       (uint64_t)logical+count>limit||!valid(owner,physical,count))return -EINVAL;
    uint64_t found[3];
    int error=aluminos_ext4_extent_step(bytes,size,size==60?0:1,0,parent,logical,seed,valid,owner,found);
    if(error<0)return error;
    error=aluminos_ext4_extent_limit(bytes,size,limit);if(error)return error;
    union {uint64_t align;unsigned char bytes[4096];} storage;
    __builtin_memcpy(storage.bytes,bytes,size);
    struct ext4_extent_header *h=(void *)storage.bytes;
    if(size==4096&&(logical<parent||!h->eh_entries||logical<EXT_FIRST_EXTENT(h)->ee_block))return -EOPNOTSUPP;
    for(unsigned i=0;i<h->eh_entries;i++) {
        struct ext4_extent *ex=EXT_FIRST_EXTENT(h)+i;
        uint64_t start=ex->ee_block,len=ext4_ext_get_actual_len(ex),block=ext4_ext_pblock(ex);
        if((logical<start+len&&start<(uint64_t)logical+count)||
           (physical<block+len&&block<physical+count))return -EINVAL;
    }
    struct inode inode={0,valid,owner};struct ext4_ext_path path={.p_hdr=h};
    ext4_ext_binsearch(&inode,&path,logical);
    struct ext4_extent ex={.ee_block=logical,.ee_len=count};
    ext4_ext_store_pblock(&ex,physical);if(unwritten)ext4_ext_mark_unwritten(&ex);
    error=native_insert_leaf(&inode,&path,&ex);if(error)return error;
    ext4_fsblk_t bad=0;
    if(!ext4_valid_extent_entries(&inode,h,parent,&bad,0))return -EINVAL;
    if(size==4096) {
        size_t offset=12+12*h->eh_max;uint32_t sum=ext4_chksum(seed,storage.bytes,offset);
        __builtin_memcpy(storage.bytes+offset,&sum,4);
    }
    __builtin_memcpy(bytes,storage.bytes,size);return 0;
}

/* Move an inline root into a newly allocated metadata block. Both outputs
 * remain private to the transaction; the caller must account for that block. */
int aluminos_ext4_extent_grow_root(void *root,size_t size,void *leaf,size_t length,
                                  uint64_t physical,uint32_t seed,valid_range valid,void *owner) {
    if(!root||!leaf||size!=60||length!=4096||!valid||physical>=(1ULL<<48)||!valid(owner,physical,1))return -EINVAL;
    uint16_t depth;__builtin_memcpy(&depth,(const unsigned char *)root+6,2);
    if(depth>=5)return -EOPNOTSUPP;
    uint64_t output[3];int error=aluminos_ext4_extent_step(root,60,depth,depth,0,0,seed,valid,owner,output);
    if(error<0)return error;
    union {uint64_t align;unsigned char bytes[60];} r;
    union {uint64_t align;unsigned char bytes[4096];} l;
    __builtin_memcpy(r.bytes,root,60);
    struct ext4_extent_header *h=(void *)r.bytes;
    if(!h->eh_entries)return -EINVAL;
    for(unsigned i=0;i<h->eh_entries;i++) {
        if(depth) {if(physical==ext4_idx_pblock(EXT_FIRST_INDEX(h)+i))return -EINVAL;}
        else {
            struct ext4_extent *ex=EXT_FIRST_EXTENT(h)+i;uint64_t start=ext4_ext_pblock(ex);
            if(physical>=start&&physical<start+ext4_ext_get_actual_len(ex))return -EINVAL;
        }
    }
    struct inode inode={depth,valid,owner};native_grow_root(&inode,r.bytes,l.bytes,physical,seed);
    __builtin_memcpy(root,r.bytes,60);__builtin_memcpy(leaf,l.bytes,4096);return 0;
}

/* Right-edge split under an index with room. Existing leaves are never
 * rewritten: the new leaf and changed root remain transaction-private. */
int aluminos_ext4_extent_branch(void *root,size_t size,const void *old_leaf,size_t old_length,
                                uint64_t old_block,void *leaf,size_t length,uint64_t new_block,
                                uint32_t seed,uint32_t parent_key,uint32_t logical,uint64_t physical,uint32_t count,
                                valid_range valid,void *owner) {
    if(!root||!old_leaf||!leaf||(size!=60&&size!=4096)||old_length!=4096||length!=4096||!valid||
       !count||count>32768||new_block>=(1ULL<<48)||physical>=(1ULL<<48)||
       count>(1ULL<<48)-physical||!valid(owner,new_block,1)||!valid(owner,physical,count)||
       (new_block>=physical&&new_block<physical+count))return -EINVAL;
    uint64_t output[3];int error=aluminos_ext4_extent_step(root,size,size==60?1:2,1,parent_key,logical,seed,valid,owner,output);
    if(error<0)return error;
    if(error!=2||output[0]!=old_block||output[2]!=(1ULL<<32))return -EOPNOTSUPP;
    uint32_t parent=output[1];
    error=aluminos_ext4_extent_step(old_leaf,4096,1,0,parent,logical,seed,valid,owner,output);
    if(error<0)return error;
    if(error!=0)return -EOPNOTSUPP;
    union {uint64_t align;unsigned char bytes[4096];} r;
    union {uint64_t align;unsigned char bytes[4096];} l,old;
    __builtin_memcpy(r.bytes,root,size);__builtin_memcpy(old.bytes,old_leaf,4096);
    struct ext4_extent_header *h=(void *)r.bytes,*previous=(void *)old.bytes;
    if(h->eh_entries==h->eh_max)return -EOPNOTSUPP;
    if(!previous->eh_entries||previous->eh_entries!=previous->eh_max)return -EINVAL;
    struct ext4_extent *last=EXT_LAST_EXTENT(previous);
    if(logical<(uint64_t)last->ee_block+ext4_ext_get_actual_len(last))return -EINVAL;
    for(unsigned i=0;i<h->eh_entries;i++) {
        uint64_t child=ext4_idx_pblock(EXT_FIRST_INDEX(h)+i);
        if(child==new_block||(child>=physical&&child<physical+count))return -EINVAL;
    }
    for(unsigned i=0;i<previous->eh_entries;i++) {
        struct ext4_extent *ex=EXT_FIRST_EXTENT(previous)+i;uint64_t start=ext4_ext_pblock(ex),end=start+ext4_ext_get_actual_len(ex);
        if((physical<end&&start<physical+count)||(new_block>=start&&new_block<end))return -EINVAL;
    }
    native_init_leaf(l.bytes);struct inode local={0,valid,owner};
    struct ext4_ext_path path={.p_hdr=(void *)l.bytes};struct ext4_extent ex={.ee_block=logical,.ee_len=count};
    ext4_ext_store_pblock(&ex,physical);ext4_fsblk_t bad=0;
    if(!ext4_valid_extent(&local,&ex))return -EINVAL;
    error=native_insert_leaf(&local,&path,&ex);if(error)return error;
    native_extent_csum(seed,(void *)l.bytes);
    struct inode index={1,valid,owner};path=(struct ext4_ext_path){.p_hdr=h};ext4_ext_binsearch_idx(&index,&path,logical);
    if(logical==path.p_idx->ei_block)return -EINVAL;
    error=native_insert_index(&index,&path,logical,new_block);if(error)return error;
    if(!ext4_valid_extent_entries(&index,h,parent_key,&bad,1))return -EINVAL;
    if(size==4096)native_extent_csum(seed,h);
    __builtin_memcpy(root,r.bytes,size);__builtin_memcpy(leaf,l.bytes,4096);return 0;
}

/* Stage one rightmost extent trim. `keep` is the first logical block to remove.
 * The returned physical range must be freed in the SAME native transaction.
 * An empty external leaf must be pruned from its parent before publication.
 * Return 1 when trimmed, 0 when no work remains; errors preserve both outputs.
 * This operation does not zero a partial EOF block or change inode size. */
int aluminos_ext4_extent_trim_last(void *bytes,size_t size,uint32_t parent,
                                  uint64_t limit,uint32_t seed,uint32_t keep,
                                  valid_range valid,void *owner,uint64_t freed[2]) {
    if(!bytes||!valid||!freed||(size!=60&&size!=4096))return -EINVAL;
    uint64_t found[3];
    int error=aluminos_ext4_extent_step(bytes,size,size==60?0:1,0,parent,keep,seed,valid,owner,found);
    if(error<0)return error;
    error=aluminos_ext4_extent_limit(bytes,size,limit);if(error)return error;
    union {uint64_t align;unsigned char bytes[4096];} storage;
    __builtin_memcpy(storage.bytes,bytes,size);
    struct ext4_extent_header *h=(void *)storage.bytes;
    /* Freeing aliased ranges would release blocks still referenced by another
     * extent. Cross-node ownership checks remain the native tree owner's job. */
    for(unsigned i=0;i<h->eh_entries;i++)for(unsigned j=0;j<i;j++) {
        struct ext4_extent *a=EXT_FIRST_EXTENT(h)+i,*b=EXT_FIRST_EXTENT(h)+j;
        uint64_t x=ext4_ext_pblock(a),y=ext4_ext_pblock(b);
        if(x<y+ext4_ext_get_actual_len(b)&&y<x+ext4_ext_get_actual_len(a))return -EINVAL;
    }
    uint64_t result[2]={0,0};int changed=0;
    if(h->eh_entries) {
        struct ext4_extent *ex=EXT_LAST_EXTENT(h);
        uint32_t start=ex->ee_block,len=ext4_ext_get_actual_len(ex);
        if((uint64_t)start+len>keep) {
            unsigned remain=keep>start?keep-start:0;
            result[0]=ext4_ext_pblock(ex)+remain;result[1]=len-remain;
            native_trim_extent(h,ex,remain);changed=1;
            if(size==4096)native_extent_csum(seed,h);
        }
    }
    if(changed)__builtin_memcpy(bytes,storage.bytes,size);
    __builtin_memcpy(freed,result,sizeof(result));return changed;
}

/* Remove a rightmost index after its child has been completely reclaimed.
 * A return of 2 means this index is now empty: prune it recursively, or reset
 * an inline root to an empty leaf, before committing. The child identity is
 * checked against the caller's verified traversal, never selected by offset. */
int aluminos_ext4_extent_drop_last_index(void *bytes,size_t size,unsigned depth,
                                        uint32_t parent,uint64_t limit,uint32_t seed,
                                        uint64_t child,valid_range valid,void *owner) {
    if(!bytes||!valid||(size!=60&&size!=4096)||!depth||depth>5||
       (size==4096&&depth==5))return -EINVAL;
    uint64_t found[3];
    int error=aluminos_ext4_extent_step(bytes,size,size==60?depth:depth+1,depth,parent,0,seed,valid,owner,found);
    if(error<0)return error;
    error=aluminos_ext4_extent_limit(bytes,size,limit);if(error)return error;
    union {uint64_t align;unsigned char bytes[4096];} storage;
    __builtin_memcpy(storage.bytes,bytes,size);struct ext4_extent_header *h=(void *)storage.bytes;
    if(ext4_idx_pblock(EXT_LAST_INDEX(h))!=child)return -EINVAL;
    for(unsigned i=0;i<h->eh_entries;i++)for(unsigned j=0;j<i;j++)
        if(ext4_idx_pblock(EXT_FIRST_INDEX(h)+i)==ext4_idx_pblock(EXT_FIRST_INDEX(h)+j))return -EINVAL;
    struct ext4_ext_path path={.p_hdr=h,.p_idx=EXT_LAST_INDEX(h)};
    native_remove_index(&path);
    if(size==4096)native_extent_csum(seed,h);
    __builtin_memcpy(bytes,storage.bytes,size);return h->eh_entries?1:2;
}

/* Called only after the exclusive owner reclaimed the entire old tree. */
int aluminos_ext4_extent_reset_root(void *bytes,size_t size) {
    if(!bytes||size!=60)return -EINVAL;
    union {uint64_t align;unsigned char bytes[60];} storage;
    __builtin_memcpy(storage.bytes,bytes,60);struct ext4_extent_header *h=(void *)storage.bytes;
    if(h->eh_magic!=EXT4_EXT_MAGIC||h->eh_entries||h->eh_depth>5||h->eh_max!=4)return -EINVAL;
    native_init_root(h);__builtin_memcpy(bytes,storage.bytes,60);return 0;
}


/* A new inode has no previous extent tree. Clear all 60 bytes, then use the
 * imported ext4_ext_tree_init header initialization. */
int aluminos_ext4_extent_new_root(void *bytes,size_t size) {
    if(!bytes||size!=60)return -EINVAL;
    union {uint64_t align;unsigned char bytes[60];} storage;
    __builtin_memset(storage.bytes,0,sizeof(storage.bytes));
    native_init_root((struct ext4_extent_header *)storage.bytes);
    __builtin_memcpy(bytes,storage.bytes,60);return 0;
}

/* Insert into an already admitted leaf at any logical position, including
 * before the first extent of an external 4096-byte leaf. When an external
 * leaf's first key decreases, the caller must rekey ancestor index nodes
 * in the same transaction. Returns -EOPNOTSUPP if the leaf is full and
 * cannot merge. */
int aluminos_ext4_extent_insert_any(void *bytes,size_t size,uint32_t parent,
                                    uint64_t limit,uint32_t seed,uint32_t logical,
                                    uint64_t physical,uint32_t count,int unwritten,
                                    valid_range valid,void *owner,
                                    uint32_t *new_first_key,int *first_changed) {
    if(!bytes||!valid||(size!=60&&size!=4096)||!count||count>32768||
       (unwritten!=0&&unwritten!=1)||(unwritten&&count==32768)||
       physical>=(1ULL<<48)||count>(1ULL<<48)-physical||
       (uint64_t)logical+count>limit||!valid(owner,physical,count))return -EINVAL;
    uint64_t found[3];
    int error=aluminos_ext4_extent_step(bytes,size,size==60?0:1,0,parent,logical,seed,valid,owner,found);
    if(error<0)return error;
    error=aluminos_ext4_extent_limit(bytes,size,limit);if(error)return error;
    union {uint64_t align;unsigned char bytes[4096];} storage;
    __builtin_memcpy(storage.bytes,bytes,size);
    struct ext4_extent_header *h=(void *)storage.bytes;
    if(size==4096&&!h->eh_entries)return -EINVAL;
    for(unsigned i=0;i<h->eh_entries;i++) {
        struct ext4_extent *ex=EXT_FIRST_EXTENT(h)+i;
        uint64_t start=ex->ee_block,len=ext4_ext_get_actual_len(ex),block=ext4_ext_pblock(ex);
        if((logical<start+len&&start<(uint64_t)logical+count)||
           (physical<block+len&&block<physical+count))return -EINVAL;
    }
    struct inode inode={0,valid,owner};struct ext4_ext_path path={.p_hdr=h};
    ext4_ext_binsearch(&inode,&path,logical);
    struct ext4_extent ex={.ee_block=logical,.ee_len=count};
    ext4_ext_store_pblock(&ex,physical);if(unwritten)ext4_ext_mark_unwritten(&ex);
    error=native_insert_leaf(&inode,&path,&ex);if(error)return error;
    uint32_t first=EXT_FIRST_EXTENT(h)->ee_block;
    struct inode check={size==60?0:1,valid,owner};ext4_fsblk_t bad=0;
    if(!ext4_valid_extent_entries(&check,h,size==4096?first:0,&bad,0))return -EINVAL;
    if(aluminos_ext4_extent_limit(storage.bytes,size,limit)!=0)return -EINVAL;
    if(size==4096)native_extent_csum(seed,h);
    __builtin_memcpy(bytes,storage.bytes,size);
    if(new_first_key)*new_first_key=first;
    if(first_changed)*first_changed=(size==4096&&first<parent)?1:0;
    return 0;
}

/* Update an index entry's ei_block from old_key down to new_key for a given
 * child block after an out-of-order insert lowered the child's first key. */
int aluminos_ext4_extent_rekey_index(void *bytes,size_t size,unsigned depth,
                                     uint32_t parent_key,uint64_t limit,
                                     uint32_t seed,uint64_t child_block,
                                     uint32_t old_key,uint32_t new_key,
                                     valid_range valid,void *owner,
                                     int *first_changed) {
    if(!bytes||!valid||(size!=60&&size!=4096)||!depth||depth>5||
       (size==4096&&depth==5)||new_key>=old_key||child_block>=(1ULL<<48))return -EINVAL;
    uint64_t found[3];
    int error=aluminos_ext4_extent_step(bytes,size,size==60?depth:depth+1,depth,
                                        parent_key,old_key,seed,valid,owner,found);
    if(error<0)return error;
    error=aluminos_ext4_extent_limit(bytes,size,limit);if(error)return error;
    union {uint64_t align;unsigned char bytes[4096];} storage;
    __builtin_memcpy(storage.bytes,bytes,size);
    struct ext4_extent_header *h=(void *)storage.bytes;
    unsigned target=h->eh_entries;
    for(unsigned i=0;i<h->eh_entries;i++) {
        struct ext4_extent_idx *ix=EXT_FIRST_INDEX(h)+i;
        for(unsigned j=0;j<i;j++)
            if(ext4_idx_pblock(ix)==ext4_idx_pblock(EXT_FIRST_INDEX(h)+j))return -EINVAL;
        if(ext4_idx_pblock(ix)==child_block&&ix->ei_block==old_key)target=i;
    }
    if(target==h->eh_entries)return -EINVAL;
    if(target>0&&new_key<=EXT_FIRST_INDEX(h)[target-1].ei_block)return -EINVAL;
    EXT_FIRST_INDEX(h)[target].ei_block=cpu_to_le32(new_key);
    uint32_t first=EXT_FIRST_INDEX(h)[0].ei_block;
    struct inode check={size==60?depth:depth+1,valid,owner};ext4_fsblk_t bad=0;
    if(!ext4_valid_extent_entries(&check,h,size==4096?first:0,&bad,depth))return -EINVAL;
    if(aluminos_ext4_extent_limit(storage.bytes,size,limit)!=0)return -EINVAL;
    if(size==4096)native_extent_csum(seed,h);
    __builtin_memcpy(bytes,storage.bytes,size);
    if(first_changed)*first_changed=(size==4096&&target==0)?1:0;
    return 0;
}

/* Split a full 4096-byte leaf at its midpoint into (old_leaf, new_leaf) and
 * insert (logical, physical, count, unwritten) into the appropriate half.
 * Both leaves are validated and checksummed before either output is modified. */
int aluminos_ext4_extent_split_leaf(void *old_leaf,size_t old_size,
                                    void *new_leaf,size_t new_size,
                                    uint32_t parent_key,uint64_t limit,
                                    uint32_t seed,uint32_t logical,
                                    uint64_t physical,uint32_t count,int unwritten,
                                    valid_range valid,void *owner,
                                    uint32_t *right_first_key,
                                    uint32_t *left_first_key,
                                    int *left_first_changed) {
    if(!old_leaf||!new_leaf||old_size!=4096||new_size!=4096||!valid||!right_first_key||
       !count||count>32768||(unwritten!=0&&unwritten!=1)||(unwritten&&count==32768)||
       physical>=(1ULL<<48)||count>(1ULL<<48)-physical||
       (uint64_t)logical+count>limit||!valid(owner,physical,count))return -EINVAL;
    uint64_t found[3];
    int error=aluminos_ext4_extent_step(old_leaf,4096,1,0,parent_key,logical,seed,valid,owner,found);
    if(error<0)return error;
    error=aluminos_ext4_extent_limit(old_leaf,4096,limit);if(error)return error;
    union {uint64_t align;unsigned char bytes[4096];} left,right;
    __builtin_memcpy(left.bytes,old_leaf,4096);
    struct ext4_extent_header *lh=(void *)left.bytes;
    if(lh->eh_entries<2)return -EINVAL;
    for(unsigned i=0;i<lh->eh_entries;i++) {
        struct ext4_extent *ex=EXT_FIRST_EXTENT(lh)+i;
        uint64_t start=ex->ee_block,len=ext4_ext_get_actual_len(ex),block=ext4_ext_pblock(ex);
        if((logical<start+len&&start<(uint64_t)logical+count)||
           (physical<block+len&&block<physical+count))return -EINVAL;
    }
    unsigned total=lh->eh_entries;
    unsigned mid=total/2;
    unsigned rcount=total-mid;
    native_init_leaf(right.bytes);
    struct ext4_extent_header *rh=(void *)right.bytes;
    __builtin_memcpy(EXT_FIRST_EXTENT(rh),EXT_FIRST_EXTENT(lh)+mid,rcount*sizeof(struct ext4_extent));
    rh->eh_entries=(uint16_t)rcount;
    __builtin_memset(EXT_FIRST_EXTENT(lh)+mid,0,rcount*sizeof(struct ext4_extent));
    lh->eh_entries=(uint16_t)mid;
    uint32_t split_key=EXT_FIRST_EXTENT(rh)->ee_block;
    struct ext4_extent_header *target=(logical<split_key)?lh:rh;
    struct inode local={0,valid,owner};
    struct ext4_ext_path path={.p_hdr=target};
    ext4_ext_binsearch(&local,&path,logical);
    struct ext4_extent ex={.ee_block=logical,.ee_len=count};
    ext4_ext_store_pblock(&ex,physical);if(unwritten)ext4_ext_mark_unwritten(&ex);
    error=native_insert_leaf(&local,&path,&ex);if(error)return error;
    if(!lh->eh_entries||!rh->eh_entries)return -EINVAL;
    uint32_t l_first=EXT_FIRST_EXTENT(lh)->ee_block;
    uint32_t r_first=EXT_FIRST_EXTENT(rh)->ee_block;
    if(l_first>=r_first)return -EINVAL;
    struct inode check={1,valid,owner};ext4_fsblk_t bad=0;
    if(!ext4_valid_extent_entries(&check,lh,l_first,&bad,0))return -EINVAL;
    if(!ext4_valid_extent_entries(&check,rh,r_first,&bad,0))return -EINVAL;
    if(aluminos_ext4_extent_limit(left.bytes,4096,r_first)!=0)return -EINVAL;
    if(aluminos_ext4_extent_limit(right.bytes,4096,limit)!=0)return -EINVAL;
    native_extent_csum(seed,lh);
    native_extent_csum(seed,rh);
    __builtin_memcpy(old_leaf,left.bytes,4096);
    __builtin_memcpy(new_leaf,right.bytes,4096);
    *right_first_key=r_first;
    if(left_first_key)*left_first_key=l_first;
    if(left_first_changed)*left_first_changed=(l_first<parent_key)?1:0;
    return 0;
}

/* Insert (key, child_block) into a non-full index node (inline 60B or external
 * 4096B) at its sorted position. Returns -EOPNOTSUPP if the node is full. */
int aluminos_ext4_extent_insert_index(void *bytes,size_t size,unsigned depth,
                                      uint32_t parent_key,uint64_t limit,
                                      uint32_t seed,uint32_t key,uint64_t child_block,
                                      valid_range valid,void *owner,
                                      int *first_changed) {
    if(!bytes||!valid||(size!=60&&size!=4096)||!depth||depth>5||
       (size==4096&&depth==5)||child_block>=(1ULL<<48)||
       !valid(owner,child_block,1)||(uint64_t)key>=limit)return -EINVAL;
    uint64_t found[3];
    int error=aluminos_ext4_extent_step(bytes,size,size==60?depth:depth+1,depth,
                                        parent_key,key,seed,valid,owner,found);
    if(error<0)return error;
    error=aluminos_ext4_extent_limit(bytes,size,limit);if(error)return error;
    union {uint64_t align;unsigned char bytes[4096];} storage;
    __builtin_memcpy(storage.bytes,bytes,size);
    struct ext4_extent_header *h=(void *)storage.bytes;
    if(h->eh_entries==h->eh_max)return -EOPNOTSUPP;
    for(unsigned i=0;i<h->eh_entries;i++) {
        struct ext4_extent_idx *ix=EXT_FIRST_INDEX(h)+i;
        if(ix->ei_block==key||ext4_idx_pblock(ix)==child_block)return -EINVAL;
    }
    struct inode index={size==60?depth:depth+1,valid,owner};
    struct ext4_ext_path path={.p_hdr=h};
    ext4_ext_binsearch_idx(&index,&path,key);
    if(key==path.p_idx->ei_block)return -EINVAL;
    error=native_insert_index(&index,&path,key,child_block);if(error)return error;
    for(unsigned i=0;i<h->eh_entries;i++)EXT_FIRST_INDEX(h)[i].ei_unused=0;
    uint32_t first=EXT_FIRST_INDEX(h)->ei_block;
    ext4_fsblk_t bad=0;
    if(!ext4_valid_extent_entries(&index,h,size==4096?first:0,&bad,depth))return -EINVAL;
    if(aluminos_ext4_extent_limit(storage.bytes,size,limit)!=0)return -EINVAL;
    if(size==4096)native_extent_csum(seed,h);
    __builtin_memcpy(bytes,storage.bytes,size);
    if(first_changed)*first_changed=(size==4096&&first<parent_key)?1:0;
    return 0;
}

/* Split a full 4096-byte external index node at its midpoint into
 * (old_idx, new_idx) and insert (key, child_block) into the appropriate half. */
int aluminos_ext4_extent_split_index(void *old_idx,size_t old_size,
                                     void *new_idx,size_t new_size,
                                     unsigned depth,uint32_t parent_key,
                                     uint64_t limit,uint32_t seed,
                                     uint32_t key,uint64_t child_block,
                                     valid_range valid,void *owner,
                                     uint32_t *right_first_key,
                                     uint32_t *left_first_key,
                                     int *left_first_changed) {
    if(!old_idx||!new_idx||old_size!=4096||new_size!=4096||!valid||!right_first_key||
       !depth||depth>=5||child_block>=(1ULL<<48)||
       !valid(owner,child_block,1)||(uint64_t)key>=limit)return -EINVAL;
    uint64_t found[3];
    int error=aluminos_ext4_extent_step(old_idx,4096,depth+1,depth,
                                        parent_key,key,seed,valid,owner,found);
    if(error<0)return error;
    error=aluminos_ext4_extent_limit(old_idx,4096,limit);if(error)return error;
    union {uint64_t align;unsigned char bytes[4096];} left,right;
    __builtin_memcpy(left.bytes,old_idx,4096);
    struct ext4_extent_header *lh=(void *)left.bytes;
    if(lh->eh_entries<2)return -EINVAL;
    for(unsigned i=0;i<lh->eh_entries;i++) {
        struct ext4_extent_idx *ix=EXT_FIRST_INDEX(lh)+i;
        if(ix->ei_block==key||ext4_idx_pblock(ix)==child_block)return -EINVAL;
    }
    unsigned total=lh->eh_entries;
    unsigned mid=total/2;
    unsigned rcount=total-mid;
    __builtin_memset(right.bytes,0,4096);
    struct ext4_extent_header *rh=(void *)right.bytes;
    rh->eh_magic=cpu_to_le16(EXT4_EXT_MAGIC);
    rh->eh_entries=(uint16_t)rcount;
    rh->eh_max=cpu_to_le16((4096-12)/12);
    rh->eh_depth=cpu_to_le16((uint16_t)depth);
    rh->eh_generation=0;
    __builtin_memcpy(EXT_FIRST_INDEX(rh),EXT_FIRST_INDEX(lh)+mid,rcount*sizeof(struct ext4_extent_idx));
    __builtin_memset(EXT_FIRST_INDEX(lh)+mid,0,rcount*sizeof(struct ext4_extent_idx));
    lh->eh_entries=(uint16_t)mid;
    uint32_t split_key=EXT_FIRST_INDEX(rh)->ei_block;
    struct ext4_extent_header *target=(key<split_key)?lh:rh;
    struct inode index={depth+1,valid,owner};
    struct ext4_ext_path path={.p_hdr=target};
    ext4_ext_binsearch_idx(&index,&path,key);
    if(key==path.p_idx->ei_block)return -EINVAL;
    error=native_insert_index(&index,&path,key,child_block);if(error)return error;
    for(unsigned i=0;i<lh->eh_entries;i++)EXT_FIRST_INDEX(lh)[i].ei_unused=0;
    for(unsigned i=0;i<rh->eh_entries;i++)EXT_FIRST_INDEX(rh)[i].ei_unused=0;
    if(!lh->eh_entries||!rh->eh_entries)return -EINVAL;
    uint32_t l_first=EXT_FIRST_INDEX(lh)->ei_block;
    uint32_t r_first=EXT_FIRST_INDEX(rh)->ei_block;
    if(EXT_LAST_INDEX(lh)->ei_block>=r_first)return -EINVAL;
    ext4_fsblk_t bad=0;
    if(!ext4_valid_extent_entries(&index,lh,l_first,&bad,depth))return -EINVAL;
    if(!ext4_valid_extent_entries(&index,rh,r_first,&bad,depth))return -EINVAL;
    if(aluminos_ext4_extent_limit(left.bytes,4096,r_first)!=0)return -EINVAL;
    if(aluminos_ext4_extent_limit(right.bytes,4096,limit)!=0)return -EINVAL;
    native_extent_csum(seed,lh);
    native_extent_csum(seed,rh);
    __builtin_memcpy(old_idx,left.bytes,4096);
    __builtin_memcpy(new_idx,right.bytes,4096);
    *right_first_key=r_first;
    if(left_first_key)*left_first_key=l_first;
    if(left_first_changed)*left_first_changed=(l_first<parent_key)?1:0;
    return 0;
}
