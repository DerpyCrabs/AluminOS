/* SPDX-License-Identifier: GPL-2.0-only */
#include "journal_adapter.h"
#include <stdbool.h>
typedef u32 tid_t;
typedef uint64_t __u64;
struct buffer_head {char *b_data;int active,locked,uptodate,dirty,output;};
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
/* Only checksum v2/v3 and bounded recovery passes are admitted here.
 * Unsupported passes/features cannot accidentally report successful work. */
static unsigned unsupported_size(void) {__builtin_trap();}
static void *unsupported_table(void) {__builtin_trap();}
#define roundup_pow_of_two(x) ((void)(x),unsupported_size())
#define jbd2_journal_init_revoke_table(x) ((void)(x),unsupported_table())
#define calc_chksums(...) (-EOPNOTSUPP)
#define fc_do_one_pass(...) (-EOPNOTSUPP)
struct jbd2_revoke_record_s {uint64_t blocknr;u32 sequence;u32 reserved;};
_Static_assert(sizeof(struct jbd2_revoke_record_s)==16,"native revoke slot ABI");
struct replay_block {uint64_t block;unsigned char bytes[4096];};
struct scan_source {
    const unsigned char *bytes;size_t blocks,visited,last;int started,revoking,payload;
    union {uint64_t align;unsigned char bytes[4096];} scratch[2];
    struct buffer_head bh[2],output_bh;
    struct replay_block *output;size_t output_capacity,output_count;
    const unsigned char *uuid;
    struct jbd2_revoke_record_s *revokes;size_t capacity,count;uint64_t volume;
};
/* Native bounded open-addressed storage; Linux retains the sequence update
 * and lookup semantics. Occupancy is separate from blocknr: block 0 contains the ext4 superblock. */
static struct jbd2_revoke_record_s *slot(journal_t *journal,uint64_t block) {
    struct scan_source *s=journal->native;
    if(!s->capacity)return NULL;
    size_t at=(block*0x9e3779b97f4a7c15ULL) & (s->capacity-1);
    for(size_t n=0;n<s->capacity;n++,at=(at+1)&(s->capacity-1)) {
        if(!s->revokes[at].reserved||s->revokes[at].blocknr==block)return &s->revokes[at];
    }
    return NULL;
}
static struct jbd2_revoke_record_s *find_revoke_record(journal_t *journal,unsigned long long block) {
    struct jbd2_revoke_record_s *entry=slot(journal,block);
    return entry&&entry->reserved?entry:NULL;
}
static int insert_revoke_hash(journal_t *journal,unsigned long long block,tid_t sequence) {
    struct scan_source *s=journal->native;
    if(block>=s->volume)return -EINVAL;
    if(s->count>=s->capacity/2)return -28;
    struct jbd2_revoke_record_s *entry=slot(journal,block);
    if(!entry)return -28;
    *entry=(struct jbd2_revoke_record_s){block,sequence,1};s->count++;return 0;
}
static int tid_gt(tid_t a,tid_t b) {return (int32_t)(a-b)>0;}
#include "revoke_table_functions.h"
int aluminos_jbd2_record_verify(const void *,size_t,u32,u32,u32,u32);
int aluminos_jbd2_descriptor_validate(const void *,u32,u32,const unsigned char *,uint64_t);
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
    unsigned index=0;while(index<2&&source->bh[index].active)index++;
    if(index==2)return -ENOMEM;
    unsigned char *data=source->scratch[index].bytes;
    __builtin_memcpy(data,source->bytes+block*4096,4096);
    if(source->revoking&&!source->payload) {
        journal_header_t *header=(void *)data;
        if(source->uuid && be32_to_cpu(header->h_blocktype)==1) {
            int error=aluminos_jbd2_descriptor_validate(data,be32_to_cpu(journal->j_superblock->s_feature_incompat),journal->j_csum_seed,source->uuid,source->volume);
            if(error)return error;
        }
        if(be32_to_cpu(header->h_blocktype)==5) {
            u32 features=be32_to_cpu(journal->j_superblock->s_feature_incompat);
            int error=aluminos_jbd2_record_verify(data,4096,features,journal->j_csum_seed,5,be32_to_cpu(header->h_sequence));
            if(error)return error;
            jbd2_journal_revoke_header_t *revoke=(void *)data;
            u32 end=be32_to_cpu(revoke->r_count),width=(features&2)?8:4;
            if(end<16||end>4092||(end-16)%width)return -EINVAL;
        }
    }
    source->bh[index]=(struct buffer_head){.b_data=(char *)data,.active=1};*out=&source->bh[index];return 0;
}
/* Descriptor and data buffers have independent lifetimes during replay. */
#define J_ASSERT(x) do {if(!(x))__builtin_trap();} while(0)
#define BUFFER_TRACE(bh,...) ((void)(bh))
static void brelse(struct buffer_head *bh) {if(bh){J_ASSERT(bh->active&&!bh->locked);bh->active=0;}}
static int jread_payload(struct buffer_head **out,journal_t *journal,unsigned long block) {
    struct scan_source *source=journal->native;source->payload=1;
    int error=jread(out,journal,block);source->payload=0;return error;
}
static struct buffer_head *__getblk(void *device,unsigned long long block,unsigned size) {
    struct scan_source *source=device;
    if(size!=4096||block>=source->volume||source->output_bh.active)return NULL;
    size_t n=0;while(n<source->output_count&&source->output[n].block!=block)n++;
    if(n==source->output_count){if(n>=source->output_capacity)return NULL;source->output[n].block=block;source->output_count++;}
    source->output_bh=(struct buffer_head){.b_data=(char *)source->output[n].bytes,.active=1,.output=1};return &source->output_bh;
}
static void lock_buffer(struct buffer_head *bh) {J_ASSERT(bh->active&&bh->output&&!bh->locked);bh->locked=1;}
static void set_buffer_uptodate(struct buffer_head *bh) {J_ASSERT(bh->locked);bh->uptodate=1;}
static void mark_buffer_dirty(struct buffer_head *bh) {J_ASSERT(bh->locked&&bh->uptodate);bh->dirty=1;}
static void unlock_buffer(struct buffer_head *bh) {J_ASSERT(bh->locked&&bh->dirty);bh->locked=0;}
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
    if(!slots||capacity<16||capacity>8192||(capacity&(capacity-1)))return -EINVAL;
    struct scan_source source={.revokes=slots,.capacity=capacity};
    journal_t journal={.native=&source};
    return jbd2_journal_test_revoke(&journal,block,sequence);
}

/* In-memory replay qualification only. The caller owns separate scratch revoke
 * slots and output blocks; neither is valid on error. No block device is
 * written, flushed, or marked clean. output_count is published only on success. */
int aluminos_jbd2_replay_resume(const void *bytes,size_t length,const uint64_t *config,const unsigned char *uuid,uint64_t volume,void *slots,size_t capacity,void *output,size_t output_capacity,size_t *output_count,uint32_t *resume) {
    if(!uuid||!slots||!output||!output_count||!volume||capacity<16||capacity>8192||(capacity&(capacity-1))||output_capacity>4096)return -EINVAL;
    int error=validate_scan(bytes,length,config);if(error)return error;
    if(!(config[3]&1))return -EOPNOTSUPP;
    journal_superblock_t super={0};
    super.s_sequence=cpu_to_be32(config[2]);super.s_start=cpu_to_be32(config[1]);super.s_feature_incompat=cpu_to_be32(config[3]);
    struct scan_source source={.bytes=bytes,.blocks=length/4096,.revokes=slots,.capacity=capacity,.volume=volume,.uuid=uuid,.output=output,.output_capacity=output_capacity};
    journal_t journal={.j_superblock=&super,.j_blocksize=4096,.j_csum_seed=config[4],.native=&source,.j_first=config[0],.j_last=length/4096,.j_fs_dev=&source};
    struct recovery_info info={0};
    error=do_one_pass(&journal,&info,PASS_SCAN);if(error)return error;
    if(journal.j_failed_commit)return -EFSBADCRC;
    if(info.nr_revokes<0||info.nr_revokes>4096)return -EOPNOTSUPP;
    __builtin_memset(slots,0,capacity*sizeof(struct jbd2_revoke_record_s));
    source.started=0;source.visited=0;source.last=0;source.revoking=1;
    error=do_one_pass(&journal,&info,PASS_REVOKE);if(error)return error;
    source.started=0;source.visited=0;source.last=0;
    error=do_one_pass(&journal,&info,PASS_REPLAY);if(error)return error;
    if(resume){resume[0]=info.end_transaction+1;resume[1]=info.head_block;}
    *output_count=source.output_count;return 0;
}

int aluminos_jbd2_replay(const void *bytes,size_t length,const uint64_t *config,const unsigned char *uuid,uint64_t volume,void *slots,size_t capacity,void *output,size_t output_capacity,size_t *output_count) {
    return aluminos_jbd2_replay_resume(bytes,length,config,uuid,volume,slots,capacity,output,output_capacity,output_count,NULL);
}
