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
    journal=(source/'fs/jbd2/journal.c').read_text()
    tags=recovery[:recovery.index('#ifndef')]
    for unit,signature in ((journal,'size_t journal_tag_bytes('),(recovery,'static inline unsigned long long read_tag_block('),(recovery,'static int count_tags(')):
        start=unit.index(signature);end=unit.index('\n}\n',start)+3
        tags+=unit[start:end]+'\n'
    (work/'tag_functions.h').write_text(tags)
    source=journal
    text=source[:source.index('#include')]
    for name in ('static __be32 jbd2_superblock_csum(', 'static int journal_check_superblock('):
        start=source.index(name);end=source.index('\n}\n',start)+3
        text+=source[start:end]+'\n'
    (work/'journal_functions.h').write_text(text)
