# SPDX-License-Identifier: GPL-2.0-only

def prepare(source,work):
    header=(source/'include/linux/jbd2.h').read_text()
    text=header[:header.index('#ifndef')]
    for name,alias in [('journal_header_s','journal_header_t'),('journal_superblock_s','journal_superblock_t')]:
        start=header.index('typedef struct '+name)
        end=header.index('} '+alias+';',start)+len('} '+alias+';')
        text+=header[start:end]+'\n'
    (work/'journal_structs.h').write_text(text)
    source=(source/'fs/jbd2/journal.c').read_text()
    text=source[:source.index('#include')]
    for name in ('static __be32 jbd2_superblock_csum(', 'static int journal_check_superblock('):
        start=source.index(name);end=source.index('\n}\n',start)+3
        text+=source[start:end]+'\n'
    (work/'journal_functions.h').write_text(text)
