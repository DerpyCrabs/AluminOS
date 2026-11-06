/* SPDX-License-Identifier: GPL-2.0-only */
#include "journal_adapter.h"
#include <stdbool.h>
typedef u32 tid_t;
typedef uint64_t __u64;
struct buffer_head {char *b_data;};
enum passtype {PASS_SCAN,PASS_REVOKE,PASS_REPLAY};
#define memcpy __builtin_memcpy
#define JBD2_DESCRIPTOR_BLOCK 1
#define JBD2_COMMIT_BLOCK 2
#define JBD2_REVOKE_BLOCK 5
#define JBD2_CRC32_CHKSUM 1
#define JBD2_CRC32_CHKSUM_SIZE 4
#define JOURNAL_REVOKE_DEFAULT_HASH 256
#define EIO 5
#define ENOMEM 12
#define pr_err(...) ((void)0)
#define pr_notice(...) ((void)0)
#define jbd2_debug(...) ((void)0)
#define cond_resched() ((void)0)
#define min(a,b) ((a)<(b)?(a):(b))
#define wrap(j,var) do {if((var)>=(j)->j_last)(var)-=(j)->j_last-(j)->j_first;} while(0)
static int tid_geq(tid_t a,tid_t b) {return (int32_t)(a-b)>=0;}
/* Only PASS_SCAN and checksum v2/v3 are admitted at the public boundary.
 * Unsupported passes/features cannot accidentally report successful work. */
static unsigned unsupported_size(void) {__builtin_trap();}
static void *unsupported_table(void) {__builtin_trap();}
#define roundup_pow_of_two(x) ((void)(x),unsupported_size())
#define jbd2_journal_init_revoke_table(x) ((void)(x),unsupported_table())
#define jbd2_do_replay(...) (-EOPNOTSUPP)
static int jbd2_journal_set_revoke(journal_t *journal,unsigned long long block,tid_t sequence) {
    (void)journal;(void)block;(void)sequence;return -EOPNOTSUPP;
}
#define calc_chksums(...) (-EOPNOTSUPP)
#define fc_do_one_pass(...) (-EOPNOTSUPP)
struct scan_source {
    const unsigned char *bytes;size_t blocks,visited,last;int started;
    union {uint64_t align;unsigned char bytes[4096];} scratch;
    struct buffer_head bh;
};
static int jread(struct buffer_head **out,journal_t *journal,unsigned long block) {
    struct scan_source *source=journal->native;
    if(block<journal->j_first||block>=journal->j_last||block>=source->blocks)return -EINVAL;
    size_t span=journal->j_last-journal->j_first;
    if(source->started) {
        size_t distance=(block+span-source->last)%span;
        if(!distance)distance=span;
        if(distance>=span-source->visited)return -EIO;
        source->visited+=distance;
    }
    source->started=1;source->last=block;
    __builtin_memcpy(source->scratch.bytes,source->bytes+block*4096,4096);
    source->bh.b_data=(char *)source->scratch.bytes;*out=&source->bh;return 0;
}
/* One private buffer, no ownership transfer and no asynchronous I/O here. */
static void brelse(struct buffer_head *bh) {(void)bh;}
#pragma GCC diagnostic push
#pragma GCC diagnostic ignored "-Wunused-function"
#pragma GCC diagnostic ignored "-Wsign-compare"
#include "recovery_functions.h"
#include "tag_functions.h"
#include "scan_functions.h"
#pragma GCC diagnostic pop
/* config: first, start, sequence, features, UUID-derived CRC seed.
 * output: first transaction, exclusive end transaction, head, failed commit.
 * A successful scan is NOT permission to replay without REVOKE and REPLAY
 * validation. Borrowed journal bytes must remain immutable for this call. */
int aluminos_jbd2_scan(const void *bytes,size_t length,const uint64_t *config,uint64_t *output) {
    if(!bytes||!config||!output||length%4096)return -EINVAL;
    size_t blocks=length/4096;
    if(blocks<1024||blocks>16384)return -EOPNOTSUPP;
    for(unsigned i=0;i<5;i++)if(config[i]>UINT32_MAX)return -EINVAL;
    u32 features=config[3];
    if((features&~0x1bU)||((features&0x18)!=8&&(features&0x18)!=16))return -EOPNOTSUPP;
    if(!config[0]||config[0]>=blocks||config[1]<config[0]||config[1]>=blocks)return -EINVAL;
    journal_superblock_t super={0};
    super.s_sequence=cpu_to_be32(config[2]);super.s_start=cpu_to_be32(config[1]);super.s_feature_incompat=cpu_to_be32(features);
    struct scan_source source={.bytes=bytes,.blocks=blocks};
    journal_t journal={.j_superblock=&super,.j_blocksize=4096,.j_csum_seed=config[4],.native=&source,.j_first=config[0],.j_last=blocks};
    struct recovery_info info={0};
    int error=do_one_pass(&journal,&info,PASS_SCAN);
    if(error)return error;
    if(info.nr_revokes<0)return -EINVAL;
    output[0]=info.start_transaction;output[1]=info.end_transaction;output[2]=info.head_block;output[3]=journal.j_failed_commit;
    return 0;
}
