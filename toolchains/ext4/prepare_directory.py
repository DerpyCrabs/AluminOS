# SPDX-License-Identifier: GPL-2.0-only
import re

def prepare(source, work):
    h=(source/'fs/ext4/ext4.h').read_text()
    d=(source/'fs/ext4/dir.c').read_text()
    n=(source/'fs/ext4/namei.c').read_text()
    text=h[:h.index('#ifndef')]
    for name in ('ext4_dir_entry_2','ext4_dir_entry_hash','ext4_dir_entry_tail'):
        start=h.index('struct '+name+' {');end=h.index('\n};',start)+3
        text+=h[start:end]+'\n'
    for name in ('ext4_hash_in_dirent','ext4_dir_rec_len','ext4_rec_len_from_disk'):
        m=re.search(r'static inline [^{};]+\b'+name+r'\(',h)
        end=h.index('\n}\n',m.start())+3;text+=h[m.start():end]+'\n'
    for unit,names in ((d,('is_fake_dir_entry','__ext4_check_dir_entry')),(n,('get_dirent_tail','ext4_dirblock_csum','ext4_dirblock_csum_verify'))):
        text+=unit[:unit.index('#include')]
        for name in names:
            m=re.search(r'^(?:static )?(?:struct [^\n]+|bool|int|__le32)\s+\*?\s*'+name+r'\(',unit,re.M)
            if not m:raise ValueError(name)
            end=unit.index('\n}\n',m.start())+3;text+=unit[m.start():end]+'\n'
    (work/'directory_functions.h').write_text(text)
