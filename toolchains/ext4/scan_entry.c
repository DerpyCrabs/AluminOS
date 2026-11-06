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
/* Only PASS_SCAN/PASS_REVOKE and checksum v2/v3 are admitted here.
 * Unsupported passes/features cannot accidentally report successful work. */
static unsigned unsupported_size(void) {__builtin_trap();}
static void *unsupported_table(void) {__builtin_trap();}
#define roundup_pow_of_two(x) ((void)(x),unsupported_size())
#define jbd2_journal_init_revoke_table(x) ((void)(x),unsupported_table())
#define jbd2_do_replay(...) (-EOPNOTSUPP)
#define calc_chksums(...) (-EOPNOTSUPP)
#define fc_do_one_pass(...) (-EOPNOTSUPP)
struct jbd2_revoke_record_s {uint64_t blocknr;u32 sequence;u32 reserved;};
_Static_assert(sizeof(struct jbd2_revoke_record_s)==16,"native revoke slot ABI");
struct scan_source {
    const unsigned char *bytes;size_t blocks,visited,last;int started,revoking;
    union {uint64_t align;unsigned char bytes[4096];} scratch;
    struct buffer_head bh;
    struct jbd2_revoke_record_s *revokes;size_t capacity,count;uint64_t volume;
};
/* Native bounded open-addressed storage; Linux retains the sequence update
 * and lookup semantics. Empty slots use block 0, rejected by this port. */
static struct jbd2_revoke_record_s *slot(journal_t *journal,uint64_t block) {
    struct scan_source *s=journal->native;
    if(!s->capacity)return NULL;
    size_t at=(block*0x9e3779b97f4a7c15ULL) & (s->capacity-1);
    for(size_t n=0;n<s->capacity;n++,at=(at+1)&(s->capacity-1)) {
        if(!s->revokes[at].blocknr||s->revokes[at].blocknr==block)return &s->revokes[at];
    }
    return NULL;
}
static struct jbd2_revoke_record_s *find_revoke_record(journal_t *journal,unsigned long long block) {
    struct jbd2_revoke_record_s *entry=slot(journal,block);
    return entry&&entry->blocknr?entry:NULL;
}
static int insert_revoke_hash(journal_t *journal,unsigned long long block,tid_t sequence) {
    struct scan_source *s=journal->native;
    if(!block||block>=s->volume)return -EINVAL;
    if(s->count>=s->capacity/2)return -28;
    struct jbd2_revoke_record_s *entry=slot(journal,block);
    if(!entry)return -28;
    *entry=(struct jbd2_revoke_record_s){block,sequence,0};s->count++;return 0;
}
static int tid_gt(tid_t a,tid_t b) {return (int32_t)(a-b)>0;}
#include "revoke_table_functions.h"
int aluminos_jbd2_record_verify(const void *,size_t,u32,u32,u32,u32);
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
    if(source->revoking) {
        journal_header_t *header=(void *)source->scratch.bytes;
        if(be32_to_cpu(header->h_blocktype)==5) {
            u32 features=be32_to_cpu(journal->j_superblock->s_feature_incompat);
            int error=aluminos_jbd2_record_verify(source->scratch.bytes,4096,features,journal->j_csum_seed,5,be32_to_cpu(header->h_sequence));
            if(error)return error;
            jbd2_journal_revoke_header_t *revoke=(void *)source->scratch.bytes;
            u32 end=be32_to_cpu(revoke->r_count),width=(features&2)?8:4;
            if(end<16||end>4092||(end-16)%width)return -EINVAL;
        }
    }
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
static int validate_scan(const void *bytes,size_t length,const uint64_t *config) {
    if(!bytes||!config||length%4096)return -EINVAL;
    size_t blocks=length/4096;
    if(blocks<1024||blocks>16384)return -EOPNOTSUPP;
    for(unsigned i=0;i<5;i++)if(config[i]>UINT32_MAX)return -EINVAL;
    u32 features=config[3];
    if((features&~0x1bU)||((features&0x18)!=8&&(features&0x18)!=16))return -EOPNOTSUPP;
    if(!config[0]||config[0]>=blocks||config[1]<config[0]||config[1]>=blocks)return -EINVAL;
    return 0;
}
int aluminos_jbd2_scan(const void *bytes,size_t length,const uint64_t *config,uint64_t *output) {
    if(!output)return -EINVAL;
    int valid=validate_scan(bytes,length,config);if(valid)return valid;
    size_t blocks=length/4096;u32 features=config[3];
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

/* Caller-owned scratch slots are untrusted/partial until this call succeeds;
 * never expose them as a mounted recovery capability on failure. */
int aluminos_jbd2_revoke_collect(const void *bytes,size_t length,const uint64_t *config,uint64_t volume,void *slots,size_t capacity,size_t *count) {
    if(!slots||!count||!volume||capacity<16||capacity>8192||(capacity&(capacity-1)))return -EINVAL;
    int error=validate_scan(bytes,length,config);
    if(error)return error;
    if(!(config[3]&1))return -EOPNOTSUPP;
    journal_superblock_t super={0};
    super.s_sequence=cpu_to_be32(config[2]);super.s_start=cpu_to_be32(config[1]);super.s_feature_incompat=cpu_to_be32(config[3]);
    struct scan_source source={.bytes=bytes,.blocks=length/4096,.revokes=slots,.capacity=capacity,.volume=volume};
    journal_t journal={.j_superblock=&super,.j_blocksize=4096,.j_csum_seed=config[4],.native=&source,.j_first=config[0],.j_last=length/4096};
    struct recovery_info info={0};
    error=do_one_pass(&journal,&info,PASS_SCAN);
    if(error)return error;
    if(journal.j_failed_commit)return -EFSBADCRC;
    /* Larger tables need a separate bounded allocator integration; do not
     * enter the donor's Linux hash-table resize path with a native table. */
    if(info.nr_revokes<0||info.nr_revokes>4096)return -EOPNOTSUPP;
    __builtin_memset(slots,0,capacity*sizeof(struct jbd2_revoke_record_s));
    source.started=0;source.visited=0;source.last=0;source.revoking=1;
    error=do_one_pass(&journal,&info,PASS_REVOKE);
    if(error)return error;
    *count=source.count;return 0;
}
/* Qualification query: the caller may use only a successfully collected map. */
int aluminos_jbd2_revoke_query(void *slots,size_t capacity,uint64_t block,u32 sequence) {
    if(!slots||!block||capacity<16||capacity>8192||(capacity&(capacity-1)))return -EINVAL;
    struct scan_source source={.revokes=slots,.capacity=capacity};
    journal_t journal={.native=&source};
    return jbd2_journal_test_revoke(&journal,block,sequence);
}
