/* SPDX-License-Identifier: GPL-2.0-only */
#include "disk_adapter.h"
#include "disk_structs.h"
_Static_assert(sizeof(struct ext4_super_block) == 1024, "superblock disk layout");
_Static_assert(offsetof(struct ext4_super_block, s_checksum) == 1020, "checksum offset");
__le32 ext4_superblock_csum(struct ext4_super_block *);
/* Admission for the initial 4KiB/256-byte-inode subset. This is deliberately
 * not a mount: group descriptors, inode tables and journal still need checking.
 * Input may be unaligned. No output is published on any rejection. */
static int probe(const void *bytes, size_t length, uint64_t device_bytes,
                       uint64_t *blocks,int recovery) {
    if (!bytes || !blocks || length != 1024) return -EINVAL;
    struct ext4_super_block es;
    __builtin_memcpy(&es, bytes, sizeof(es));
    if (es.s_magic != 0xef53 || es.s_rev_level != 1) return -EINVAL;
    if (es.s_checksum_type != 1 || !(es.s_feature_ro_compat & 0x400)) return -EOPNOTSUPP;
    if (es.s_checksum != ext4_superblock_csum(&es)) return -EINVAL;
    /* Explicit initial feature allowlist, not a claim that ext4 cannot read
     * unknown COMPAT features. Recovery-required volumes are not mounted here. */
    if ((es.s_feature_compat & ~0x24U) || (es.s_feature_incompat & ~(recovery?0x2c6U:0x2c2U))
        || (es.s_feature_ro_compat & ~0x44bU)) return -EOPNOTSUPP;
    if ((es.s_feature_incompat & 0x2c2U) != 0x2c2U
        || !(es.s_feature_compat & 4)) return -EOPNOTSUPP;
    if (es.s_log_block_size != 2 || es.s_log_cluster_size != 2
        || es.s_inode_size != 256 || es.s_desc_size != 64) return -EOPNOTSUPP;
    if ((es.s_state!=1 && !(recovery && es.s_state==0 && (es.s_feature_incompat&4)))
        || es.s_last_orphan || es.s_journal_dev) return -EOPNOTSUPP;
    uint64_t count = es.s_blocks_count_lo | ((uint64_t)es.s_blocks_count_hi << 32);
    if (!count || count > device_bytes / 4096 || es.s_first_data_block != 0
        || !es.s_blocks_per_group || es.s_blocks_per_group > 32768
        || es.s_clusters_per_group != es.s_blocks_per_group
        || !es.s_inodes_per_group || es.s_inodes_per_group > 32768
        || es.s_inodes_per_group % 16 || !es.s_inodes_count
        || es.s_first_ino < 11 || es.s_first_ino > es.s_inodes_count
        || !es.s_journal_inum || es.s_journal_inum > es.s_inodes_count
        || es.s_log_groups_per_flex > 31) return -EINVAL;
    uint64_t groups = (count + es.s_blocks_per_group - 1) / es.s_blocks_per_group;
    if (groups * es.s_inodes_per_group != es.s_inodes_count) return -EINVAL;
    *blocks = count;
    return 0;
}

int aluminos_ext4_probe(const void *bytes,size_t length,uint64_t device_bytes,uint64_t *blocks) {
    return probe(bytes,length,device_bytes,blocks,0);
}
/* Separate recovery-only admission; callers may not publish file handles from
 * this result or assume that the filesystem is clean. */
int aluminos_ext4_probe_recovery(const void *bytes,size_t length,uint64_t device_bytes,uint64_t *blocks) {
    return probe(bytes,length,device_bytes,blocks,1);
}
