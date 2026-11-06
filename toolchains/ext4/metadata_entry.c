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
        || (es.s_last_orphan && recovery!=2) || es.s_journal_dev) return -EOPNOTSUPP;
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
    if(es.s_last_orphan && (!(es.s_feature_incompat&4)||es.s_last_orphan<es.s_first_ino||
       es.s_last_orphan>es.s_inodes_count||es.s_last_orphan==es.s_journal_inum))return -EINVAL;
    *blocks = count;
    return 0;
}

int aluminos_ext4_probe(const void *bytes,size_t length,uint64_t device_bytes,uint64_t *blocks) {
    return probe(bytes,length,device_bytes,blocks,0);
}
/* Separate recovery-only admission; callers may not publish file handles from
 * this result or assume that the filesystem is clean. */
int aluminos_ext4_probe_recovery(const void *bytes,size_t length,uint64_t device_bytes,uint64_t *blocks) {
    return probe(bytes,length,device_bytes,blocks,2);
}
/* Private orphan codec view, never public mount admission. Preserve the
 * caller's real superblock separately; this view cannot authorize clean state.
 * Clean admission and finalization still reject nonempty orphan lists. */
int aluminos_ext4_orphan_metadata(const void *bytes,size_t length,uint64_t capacity,void *output) {
    if(!output)return -EINVAL;
    uint64_t blocks;int error=probe(bytes,length,capacity,&blocks,2);if(error)return error;
    struct ext4_super_block es;__builtin_memcpy(&es,bytes,1024);
    es.s_last_orphan=0;es.s_feature_incompat&=~4U;es.s_state=1;es.s_checksum=ext4_superblock_csum(&es);
    __builtin_memcpy(output,&es,1024);return 0;
}
/* Recovery inspection may read a valid orphan-bearing volume, but must not
 * persist this view. The strict recovery_metadata below remains the only clean
 * transition and continues to reject a nonempty orphan list. */
int aluminos_ext4_recovery_inspection(const void *bytes,size_t length,uint64_t capacity,void *output) {
    uint64_t blocks;int error=probe(bytes,length,capacity,&blocks,2);if(error)return error;
    struct ext4_super_block es;__builtin_memcpy(&es,bytes,1024);
    if(!(es.s_feature_incompat&4))return -EINVAL;
    return aluminos_ext4_orphan_metadata(bytes,length,capacity,output);
}
/* Private metadata-reader view. This never modifies a disk or authenticates a
 * clean mount: the original dirty superblock must remain in the recovery owner.
 * Existing checksum/geometry helpers can inspect static group/inode metadata
 * using this view while public clean-volume admission stays unchanged. */
int aluminos_ext4_recovery_metadata(const void *bytes,size_t length,uint64_t capacity,void *output) {
    if(!output)return -EINVAL;
    uint64_t blocks;int error=probe(bytes,length,capacity,&blocks,1);if(error)return error;
    struct ext4_super_block es;__builtin_memcpy(&es,bytes,1024);
    if(!(es.s_feature_incompat&4))return -EINVAL;
    es.s_feature_incompat&=~4U;es.s_state=1;es.s_checksum=ext4_superblock_csum(&es);
    __builtin_memcpy(output,&es,1024);return 0;
}

/* Recovery may replay counters/timestamps in block zero. Changing geometry or
 * journal identity requires reopening the mapping, not reusing an old owner. */
int aluminos_ext4_replayed_super(const void *before,const void *after,uint64_t capacity) {
    uint64_t blocks;int error=probe(after,1024,capacity,&blocks,2);if(error)return error;
    struct ext4_super_block a,b;__builtin_memcpy(&a,before,1024);__builtin_memcpy(&b,after,1024);
    if(!(b.s_feature_incompat&4))return -EINVAL;
    uint64_t free_blocks=b.s_free_blocks_count_lo|((uint64_t)b.s_free_blocks_count_hi<<32);
    if(free_blocks>blocks || b.s_free_inodes_count>b.s_inodes_count)return -EINVAL;
#define SAME(field) if(a.field!=b.field)return -EOPNOTSUPP
    SAME(s_inodes_count);SAME(s_blocks_count_lo);SAME(s_blocks_count_hi);
    SAME(s_first_data_block);SAME(s_blocks_per_group);SAME(s_clusters_per_group);
    SAME(s_inodes_per_group);SAME(s_log_groups_per_flex);SAME(s_first_ino);
    SAME(s_creator_os);SAME(s_reserved_gdt_blocks);
    SAME(s_feature_compat);SAME(s_feature_incompat);SAME(s_feature_ro_compat);
    SAME(s_journal_inum);SAME(s_journal_dev);
#undef SAME
    for(unsigned i=0;i<16;i++)if(a.s_uuid[i]!=b.s_uuid[i]||a.s_journal_uuid[i]!=b.s_journal_uuid[i])return -EOPNOTSUPP;
    return 0;
}

/* ext4_setup_super's recovery-bit transition for an exclusively owned clean
 * volume. Native code must persist it before publishing a journal transaction. */
int aluminos_ext4_begin_write(const void *bytes,size_t length,uint64_t capacity,void *output) {
    if(!output)return -EINVAL;
    uint64_t blocks;int error=probe(bytes,length,capacity,&blocks,0);if(error)return error;
    struct ext4_super_block es;__builtin_memcpy(&es,bytes,1024);
    es.s_feature_incompat|=4U;es.s_checksum=ext4_superblock_csum(&es);
    __builtin_memcpy(output,&es,1024);return 0;
}

/* Merge privately staged clean-view metadata back into its recovery owner.
 * Never publish the private view: retain the actual orphan head and recovery
 * bit, and reject geometry/journal changes before returning any output. */
int aluminos_ext4_recovery_update(const void *actual,const void *staged,uint64_t capacity,void *output) {
    if(!output)return -EINVAL;
    uint64_t blocks;int error=probe(actual,1024,capacity,&blocks,2);if(error)return error;
    error=probe(staged,1024,capacity,&blocks,0);if(error)return error;
    struct ext4_super_block a,b;__builtin_memcpy(&a,actual,1024);__builtin_memcpy(&b,staged,1024);
    if(!(a.s_feature_incompat&4))return -EINVAL;
    b.s_feature_incompat|=4;b.s_last_orphan=a.s_last_orphan;b.s_checksum=ext4_superblock_csum(&b);
    error=aluminos_ext4_replayed_super(actual,&b,capacity);if(error)return error;
    __builtin_memcpy(output,&b,1024);return 0;
}
