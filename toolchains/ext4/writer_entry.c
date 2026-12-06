/* SPDX-License-Identifier: GPL-2.0-only */
#include "journal_adapter.h"
struct buffer_head {char *b_data;size_t b_size;};
#include "writer_functions.h"
struct native_journal_block {uint64_t block;unsigned char bytes[4096];};
static void header(void *bytes,u32 kind,u32 sequence) {
    journal_header_t *h=bytes;
    h->h_magic=cpu_to_be32(JBD2_MAGIC_NUMBER);
    h->h_blocktype=cpu_to_be32(kind);h->h_sequence=cpu_to_be32(sequence);
}
/* Pure preparation, no disk writes or success/durability acknowledgement.
 * Caller supplies disjoint aligned input/output; no pointers are retained.
 * One bounded descriptor, payloads, commit. Native submission must persist
 * payloads before commit and commit before checkpoint/reusing journal space. */
int aluminos_jbd2_encode(u32 features,u32 sequence,const unsigned char *uuid,
                        uint64_t volume,const struct native_journal_block *blocks,size_t count,
                        uint64_t seconds,u32 nanoseconds,void *output,size_t length) {
    if(!uuid||!blocks||!output||!volume||!count||count>240||length!=(count+2)*4096||nanoseconds>=1000000000)return -EINVAL;
    if(features!=9&&features!=11&&features!=17&&features!=19)return -EOPNOTSUPP;
    for(size_t i=0;i<count;i++) {
        if(blocks[i].block>=volume||(!(features&2)&&blocks[i].block>0xffffffffULL))return -EINVAL;
        for(size_t k=0;k<i;k++)if(blocks[k].block==blocks[i].block)return -EINVAL;
    }
    journal_superblock_t super={0};super.s_feature_incompat=cpu_to_be32(features);
    journal_t j={.j_superblock=&super,.j_blocksize=4096,.j_csum_seed=jbd2_chksum(~0U,uuid,16)};
    size_t tag_bytes=journal_tag_bytes(&j);
    if(12+count*tag_bytes+16+4>4096)return -EINVAL;
    __builtin_memset(output,0,length);
    char *descriptor=output;header(descriptor,1,sequence);
    char *tagp=descriptor+12;
    for(size_t i=0;i<count;i++) {
        char *payload=descriptor+(i+1)*4096;
        __builtin_memcpy(payload,blocks[i].bytes,4096);
        u32 first;__builtin_memcpy(&first,payload,4);
        u32 flags=i?JBD2_FLAG_SAME_UUID:0;
        if(first==cpu_to_be32(JBD2_MAGIC_NUMBER)) {__builtin_memset(payload,0,4);flags|=JBD2_FLAG_ESCAPE;}
        if(i==count-1)flags|=JBD2_FLAG_LAST_TAG;
        union {journal_block_tag_t v2;journal_block_tag3_t v3;} tag_storage;
        __builtin_memset(&tag_storage,0,sizeof(tag_storage));
        journal_block_tag_t *tag=&tag_storage.v2;
        write_tag_block(&j,tag,blocks[i].block);tag->t_flags=cpu_to_be16(flags);
        struct buffer_head data={payload,4096};
        jbd2_block_tag_csum_set(&j,tag,&data,sequence);
        __builtin_memcpy(tagp,&tag_storage,tag_bytes);tagp+=tag_bytes;
        if(i==0){__builtin_memcpy(tagp,uuid,16);tagp+=16;}
    }
    struct buffer_head desc={descriptor,4096};jbd2_descriptor_block_csum_set(&j,&desc);
    char *commit=descriptor+(count+1)*4096;header(commit,2,sequence);
    struct commit_header *h=(void *)commit;
    h->h_commit_sec=__builtin_bswap64(seconds);h->h_commit_nsec=cpu_to_be32(nanoseconds);
    struct buffer_head cb={commit,4096};jbd2_commit_block_csum_set(&j,&cb);
    return 0;
}
