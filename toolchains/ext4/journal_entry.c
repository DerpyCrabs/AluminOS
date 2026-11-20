/* SPDX-License-Identifier: GPL-2.0-only */
#include "journal_adapter.h"
#include "disk_structs.h"
#pragma GCC diagnostic push
#pragma GCC diagnostic ignored "-Wsign-compare"
#include "journal_functions.h"
#pragma GCC diagnostic pop
_Static_assert(sizeof(journal_superblock_t)==1024,"JBD2 superblock layout");
_Static_assert(offsetof(journal_superblock_t,s_checksum)==252,"JBD2 checksum offset");
_Static_assert(offsetof(journal_superblock_t,s_head)==88,"JBD2 head offset");
int aluminos_ext4_probe(const void *,size_t,uint64_t,uint64_t *);
int aluminos_ext4_probe_recovery(const void *,size_t,uint64_t,uint64_t *);
/* Validate a clean internal journal. Dirty logs are not silently ignored or
 * replayed by this read-only admission path. */
static int journal_admit(const void *super,size_t slen,uint64_t capacity,
                         const void *bytes,size_t length,uint32_t journal_blocks,int recovery,uint64_t *output) {
    if (!bytes || length!=4096) return -EINVAL;
    uint64_t blocks;
    int error=recovery?aluminos_ext4_probe_recovery(super,slen,capacity,&blocks):aluminos_ext4_probe(super,slen,capacity,&blocks);
    if (error) return error;
    journal_superblock_t disk;__builtin_memcpy(&disk,bytes,1024);
    if (be32_to_cpu(disk.s_header.h_blocktype)!=4) return -EOPNOTSUPP;
    if (be32_to_cpu(disk.s_feature_compat) || (be32_to_cpu(disk.s_feature_incompat)&~0x1bU)
        || be32_to_cpu(disk.s_feature_ro_compat)) return -EOPNOTSUPP;
    journal_t journal={.j_superblock=&disk,.j_blocksize=4096,.j_total_len=journal_blocks};
    error=journal_check_superblock(&journal);
    if (error) return error;
    if (be32_to_cpu(disk.s_first)>=be32_to_cpu(disk.s_maxlen)
        || be32_to_cpu(disk.s_nr_users)!=1 || disk.s_dynsuper || disk.s_num_fc_blks) return -EINVAL;
    /* The internal journal is selected by inode. tune2fs can change the
     * filesystem UUID while preserving the journal and its checksum seed. */
    if(recovery) {
        struct ext4_super_block es;__builtin_memcpy(&es,super,1024);
        u32 first=be32_to_cpu(disk.s_first),last=be32_to_cpu(disk.s_maxlen),start=be32_to_cpu(disk.s_start);
        u32 features=be32_to_cpu(disk.s_feature_incompat);
        if(!(es.s_feature_incompat&4))return -EINVAL;
        if((features&0x18)!=8 && (features&0x18)!=16)return -EOPNOTSUPP;
        if(start && (start<first||start>=last))return -EINVAL;
        if(disk.s_errno)return -117;
        uint64_t values[7]={blocks,last,first,start,be32_to_cpu(disk.s_sequence),features,jbd2_chksum(~0U,disk.s_uuid,16)};
        __builtin_memcpy(output,values,sizeof(values));return 0;
    }
    if (disk.s_start || disk.s_errno) return -117; /* recovery/repair required */
    return 0;
}

int aluminos_ext4_journal(const void *super,size_t slen,uint64_t capacity,const void *bytes,size_t length,uint32_t journal_blocks) {
    return journal_admit(super,slen,capacity,bytes,length,journal_blocks,0,NULL);
}
/* Output parameters belong only to a recovery context, not normal file I/O.
 * This validates headers; journal extents/ownership require separate admission. */
int aluminos_ext4_journal_recovery(const void *super,size_t slen,uint64_t capacity,const void *bytes,size_t length,uint32_t journal_blocks,uint64_t *output) {
    if(!output)return -EINVAL;
    return journal_admit(super,slen,capacity,bytes,length,journal_blocks,1,output);
}

/* Pure preparation. Only a native ReplayDurable owner may persist this header.
 * Fast commits are rejected by admission, so Linux's fast-commit flag toggle
 * does not apply. The original journal must remain intact until replay FLUSH. */
int aluminos_jbd2_empty(const void *super,size_t slen,uint64_t capacity,
                       const void *bytes,size_t length,uint32_t journal_blocks,
                       uint32_t sequence,uint32_t head,void *output) {
    uint64_t parameters[7];
    if(!output)return -EINVAL;
    int error=journal_admit(super,slen,capacity,bytes,length,journal_blocks,1,parameters);
    if(error)return error;
    if(head<parameters[2]||head>=parameters[1])return -EINVAL;
    journal_superblock_t disk;__builtin_memcpy(&disk,bytes,1024);
    journal_t journal={.j_superblock=&disk,.j_blocksize=4096,.j_total_len=journal_blocks,
                       .j_tail_sequence=sequence,.j_head=head};
    native_empty_fields(&journal);
    disk.s_checksum=jbd2_superblock_csum(&disk);
    __builtin_memcpy(output,bytes,4096);__builtin_memcpy(output,&disk,1024);
    return 0;
}

/* Clean writer admission: no implicit recovery and no checksum feature upgrade. */
int aluminos_ext4_journal_writer(const void *super,size_t slen,uint64_t capacity,const void *bytes,size_t length,uint32_t journal_blocks,uint64_t *output) {
    if(!output)return -EINVAL;
    int error=journal_admit(super,slen,capacity,bytes,length,journal_blocks,0,NULL);if(error)return error;
    journal_superblock_t disk;__builtin_memcpy(&disk,bytes,1024);
    u32 features=be32_to_cpu(disk.s_feature_incompat);
    if(features!=9&&features!=11&&features!=17&&features!=19)return -EOPNOTSUPP;
    uint64_t blocks;error=aluminos_ext4_probe(super,slen,capacity,&blocks);if(error)return error;
    uint64_t values[7]={blocks,be32_to_cpu(disk.s_maxlen),be32_to_cpu(disk.s_first),0,be32_to_cpu(disk.s_sequence),features,jbd2_chksum(~0U,disk.s_uuid,16)};
    __builtin_memcpy(output,values,sizeof(values));return 0;
}
/* Native equivalent of the buffer mutation in jbd2_journal_update_sb_log_tail.
 * The native owner supplies the write and barrier, not Linux buffer_head I/O. */
int aluminos_jbd2_activate(const void *bytes,size_t length,u32 sequence,u32 start,void *output) {
    if(!bytes||!output||length!=4096)return -EINVAL;
    journal_superblock_t disk;__builtin_memcpy(&disk,bytes,1024);
    if(disk.s_start||start<be32_to_cpu(disk.s_first)||start>=be32_to_cpu(disk.s_maxlen))return -EINVAL;
    disk.s_sequence=cpu_to_be32(sequence);disk.s_start=cpu_to_be32(start);
    disk.s_checksum=jbd2_superblock_csum(&disk);
    __builtin_memcpy(output,bytes,4096);__builtin_memcpy(output,&disk,1024);return 0;
}
