/* SPDX-License-Identifier: GPL-2.0-only */
#include "journal_adapter.h"
#include "disk_structs.h"
#pragma GCC diagnostic push
#pragma GCC diagnostic ignored "-Wsign-compare"
#include "journal_functions.h"
#pragma GCC diagnostic pop
_Static_assert(sizeof(journal_superblock_t)==1024,"JBD2 superblock layout");
_Static_assert(offsetof(journal_superblock_t,s_checksum)==252,"JBD2 checksum offset");
int aluminos_ext4_probe(const void *,size_t,uint64_t,uint64_t *);
/* Validate a clean internal journal. Dirty logs are not silently ignored or
 * replayed by this read-only admission path. */
int aluminos_ext4_journal(const void *super,size_t slen,uint64_t capacity,
                         const void *bytes,size_t length,uint32_t journal_blocks) {
    if (!bytes || length!=4096) return -EINVAL;
    uint64_t blocks;
    int error=aluminos_ext4_probe(super,slen,capacity,&blocks);
    if (error) return error;
    struct ext4_super_block es;__builtin_memcpy(&es,super,1024);
    journal_superblock_t disk;__builtin_memcpy(&disk,bytes,1024);
    if (be32_to_cpu(disk.s_header.h_blocktype)!=4) return -EOPNOTSUPP;
    if (be32_to_cpu(disk.s_feature_compat) || (be32_to_cpu(disk.s_feature_incompat)&~0x1bU)
        || be32_to_cpu(disk.s_feature_ro_compat)) return -EOPNOTSUPP;
    journal_t journal={.j_superblock=&disk,.j_blocksize=4096,.j_total_len=journal_blocks};
    error=journal_check_superblock(&journal);
    if (error) return error;
    if (be32_to_cpu(disk.s_first)>=be32_to_cpu(disk.s_maxlen)
        || be32_to_cpu(disk.s_nr_users)!=1 || disk.s_dynsuper || disk.s_num_fc_blks) return -EINVAL;
    for (unsigned i=0;i<16;i++) if (disk.s_uuid[i]!=es.s_uuid[i]) return -EINVAL;
    if (disk.s_start || disk.s_errno) return -117; /* recovery/repair required */
    return 0;
}
