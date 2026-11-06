# SPDX-License-Identifier: GPL-2.0-only

def prepare(source,work):
    header=(source/'include/linux/jbd2.h').read_text()
    text=header[:header.index('#ifndef')]
    for name,alias in [('journal_header_s','journal_header_t'),('journal_superblock_s','journal_superblock_t'),('journal_block_tag_s','journal_block_tag_t'),('journal_block_tag3_s','journal_block_tag3_t'),('jbd2_journal_revoke_header_s','jbd2_journal_revoke_header_t')]:
        start=header.index('typedef struct '+name)
        end=header.index('} '+alias+';',start)+len('} '+alias+';')
        text+=header[start:end]+'\n'
    for name in ('commit_header','jbd2_journal_block_tail'):
        start=header.index('struct '+name+' {');end=header.index('\n};',start)+3
        text+=header[start:end]+'\n'
    (work/'journal_structs.h').write_text(text)
    recovery=(source/'fs/jbd2/recovery.c').read_text()
    recovered=recovery[:recovery.index('#ifndef')]
    for name in ('jbd2_descriptor_block_csum_verify','jbd2_commit_block_csum_verify','jbd2_block_tag_csum_verify'):
        start=recovery.index('static int '+name+'(');end=recovery.index('\n}\n',start)+3
        recovered+=recovery[start:end]+'\n'
    (work/'recovery_functions.h').write_text(recovered)
    start=recovery.index('static int scan_revoke_records(journal_t *journal,');end=recovery.index('\n}\n',start)+3
    (work/'revoke_functions.h').write_text(recovery[:recovery.index('#ifndef')]+recovery[start:end]+'\n')
    commit=(source/'fs/jbd2/commit.c').read_text()
    journal=(source/'fs/jbd2/journal.c').read_text()
    tags=recovery[:recovery.index('#ifndef')]
    for unit,signature in ((journal,'size_t journal_tag_bytes('),(recovery,'static inline unsigned long long read_tag_block('),(recovery,'static int count_tags(')):
        start=unit.index(signature);end=unit.index('\n}\n',start)+3
        tags+=('static ' if signature.startswith('size_t ') else '')+unit[start:end]+'\n'
    (work/'tag_functions.h').write_text(tags)
    scan=recovery[:recovery.index('#ifndef')]
    start=recovery.index('struct recovery_info\n');end=recovery.index('\n};',start)+3
    scan+=recovery[start:end]+'\n'
    start=recovery.index('static bool jbd2_commit_block_csum_verify_partial(');end=recovery.index('\n}\n',start)+3
    partial=recovery[start:end]
    partial=partial.replace('void *tmpbuf;', 'unsigned char storage[4096] = {0};\n\tvoid *tmpbuf;')
    partial=partial.replace('kzalloc(j->j_blocksize, GFP_KERNEL)', 'storage').replace('kfree(tmpbuf);','/* bounded stack storage */')
    scan+=partial+'\n'
    start=recovery.index('static int scan_revoke_records(journal_t *journal,');end=recovery.index('\n}\n',start)+3
    scan+=recovery[start:end]+'\n'
    start=recovery.index('static __always_inline int jbd2_do_replay(');end=recovery.index('\n}\n',start)+3
    replay=recovery[start:end].replace('static __always_inline int','static int').replace('jread(&obh,','jread_payload(&obh,')
    scan+=replay+'\n'
    start=recovery.index('static int do_one_pass(journal_t *journal,',recovery.index('static __always_inline int jbd2_do_replay'))
    end=recovery.index('\n}\n',start)+3
    scan+=recovery[start:end]+'\n'
    (work/'scan_functions.h').write_text(scan)
    revoke=(source/'fs/jbd2/revoke.c').read_text()
    table=revoke[:revoke.index('#ifndef')]
    for name in ('jbd2_journal_set_revoke','jbd2_journal_test_revoke'):
        start=revoke.index('int '+name+'(');end=revoke.index('\n}\n',start)+3
        table+='static '+revoke[start:end]+'\n'
    (work/'revoke_table_functions.h').write_text(table)
    source=journal
    text=source[:source.index('#include')]
    for name in ('static __be32 jbd2_superblock_csum(', 'static int journal_check_superblock('):
        start=source.index(name);end=source.index('\n}\n',start)+3
        text+=source[start:end]+'\n'
    # Keep Linux's on-disk empty-journal field transition verbatim. Its buffer
    # locks and write submission are owned by the native async state machine.
    start=source.index('static void jbd2_mark_journal_empty(')
    begin=source.index('\tsb->s_sequence =',start)
    end=source.index('\tif (jbd2_has_feature_fast_commit',begin)
    text+='static void native_empty_fields(journal_t *journal) {\n'
    text+='journal_superblock_t *sb = journal->j_superblock;\n'
    text+=source[begin:end]+'}\n'
    (work/'journal_functions.h').write_text(text)

    writer=commit[:commit.index('#include')]
    for signature in ('static void jbd2_commit_block_csum_set(', 'static void write_tag_block(', 'static void jbd2_block_tag_csum_set('):
        start=commit.index(signature);end=commit.index('\n}\n',start)+3
        function=commit[start:end]
        # Our transaction owns a contiguous payload; no Linux folio mapping.
        function=function.replace('kmap_local_folio(bh->b_folio, bh_offset(bh))','(__u8 *)bh->b_data').replace('kunmap_local(addr);','/* native owned buffer */')
        writer+=function+'\n'
    writer+=journal[:journal.index('#include')]
    for signature in ('void jbd2_descriptor_block_csum_set(', 'size_t journal_tag_bytes('):
        start=journal.index(signature);end=journal.index('\n}\n',start)+3
        writer+='static '+journal[start:end]+'\n'
    (work/'writer_functions.h').write_text(writer)
