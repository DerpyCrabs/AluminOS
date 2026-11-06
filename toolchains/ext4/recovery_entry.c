/* SPDX-License-Identifier: GPL-2.0-only */
#include "journal_adapter.h"
#include "recovery_functions.h"
_Static_assert(offsetof(struct commit_header,h_chksum)==16,"commit checksum offset");
_Static_assert(sizeof(journal_block_tag3_t)==16,"v3 tag size");
/* Integrity gates for recovery, NOT transaction ordering or replay acceptance.
 * The caller must first admit the journal superblock and derive seed from UUID.
 * Initially recovery supports checksum v2/v3; checksum-less logs are rejected. */
static int context(journal_t *j,journal_superblock_t *super,u32 features,u32 seed) {
    if((features&~0x1bU) || ((features&0x18)!=8 && (features&0x18)!=16))return -EOPNOTSUPP;
    super->s_feature_incompat=cpu_to_be32(features);
    *j=(journal_t){super,4096,0,seed,NULL};return 0;
}
int aluminos_jbd2_record_verify(const void *bytes,size_t length,u32 features,u32 seed,u32 type,u32 sequence) {
    if(!bytes||length!=4096)return -EINVAL;
    if(type!=1 && type!=2 && type!=5)return -EOPNOTSUPP;
    journal_superblock_t super={0};journal_t journal;
    int error=context(&journal,&super,features,seed);if(error)return error;
    union {uint64_t align;unsigned char bytes[4096];} copy;
    __builtin_memcpy(copy.bytes,bytes,4096);
    journal_header_t *header=(void *)copy.bytes;
    if(be32_to_cpu(header->h_magic)!=JBD2_MAGIC_NUMBER || be32_to_cpu(header->h_blocktype)!=type || be32_to_cpu(header->h_sequence)!=sequence)return -EINVAL;
    int valid=type==2?jbd2_commit_block_csum_verify(&journal,copy.bytes):jbd2_descriptor_block_csum_verify(&journal,copy.bytes);
    return valid?0:-EFSBADCRC;
}
int aluminos_jbd2_data_verify(const void *bytes,size_t length,u32 features,u32 seed,u32 sequence,u32 checksum) {
    if(!bytes||length!=4096)return -EINVAL;
    journal_superblock_t super={0};journal_t journal;
    int error=context(&journal,&super,features,seed);if(error)return error;
    if((features&8) && checksum>65535)return -EINVAL;
    journal_block_tag_t tag={0};journal_block_tag3_t tag3={0};
    tag.t_checksum=cpu_to_be16(checksum);tag3.t_checksum=cpu_to_be32(checksum);
    return jbd2_block_tag_csum_verify(&journal,&tag,&tag3,(void *)bytes,sequence)?0:-EFSBADCRC;
}

/* The donor scanner targets an explicit native sink, not Linux global state.
 * Validate the entire record before publishing any output. */
struct buffer_head {char *b_data;};
typedef u32 tid_t;
enum passtype {PASS_SCAN,PASS_REVOKE};
struct recovery_info {int nr_revokes;};
struct revoke_sink {uint64_t *blocks,volume;size_t capacity,count;u32 sequence;int publish;};
static int jbd2_journal_set_revoke(journal_t *journal,unsigned long long block,tid_t sequence) {
    struct revoke_sink *sink=journal->native;
    if(sequence!=sink->sequence || !block || block>=sink->volume)return -EINVAL;
    if(sink->count>=sink->capacity)return -28;
    if(sink->publish)sink->blocks[sink->count]=block;
    sink->count++;return 0;
}
#include "revoke_functions.h"
int aluminos_jbd2_revoke_read(const void *bytes,size_t length,u32 features,u32 seed,u32 sequence,uint64_t volume,uint64_t *blocks,size_t capacity,size_t *count) {
    if(!count || (!blocks && capacity) || !volume)return -EINVAL;
    if(!(features&1))return -EOPNOTSUPP;
    int error=aluminos_jbd2_record_verify(bytes,length,features,seed,5,sequence);
    if(error)return error;
    union {uint64_t align;unsigned char bytes[4096];} copy;
    __builtin_memcpy(copy.bytes,bytes,4096);
    jbd2_journal_revoke_header_t *header=(void *)copy.bytes;
    u32 end=be32_to_cpu(header->r_count);
    unsigned width=(features&2)?8:4;
    if(end<sizeof(*header) || end>4092 || (end-sizeof(*header))%width)return -EINVAL;
    journal_superblock_t super={0};journal_t journal;
    error=context(&journal,&super,features,seed);if(error)return error;
    struct revoke_sink sink={blocks,volume,capacity,0,sequence,0};journal.native=&sink;
    struct buffer_head bh={(char *)copy.bytes};struct recovery_info info={0};
    error=scan_revoke_records(&journal,PASS_SCAN,&bh,sequence,&info);
    if(error)return error;
    if((size_t)info.nr_revokes>capacity)return -28;
    error=scan_revoke_records(&journal,PASS_REVOKE,&bh,sequence,&info);
    if(error)return error;
    sink.publish=1;sink.count=0;
    error=scan_revoke_records(&journal,PASS_REVOKE,&bh,sequence,&info);
    if(error)return error;
    *count=sink.count;return 0;
}
