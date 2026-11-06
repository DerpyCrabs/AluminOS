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
    *j=(journal_t){super,4096,0,seed};return 0;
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
