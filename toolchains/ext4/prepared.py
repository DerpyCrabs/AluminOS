# SPDX-License-Identifier: GPL-2.0-only
"""Reject stale generated Linux code before compiling the native port.
This is a reproducibility receipt, not a signature or a qualification result.
"""
import hashlib
import json
from pathlib import Path
import sys
from check import VERSION, ARCHIVE_SHA

OUTPUTS=('directory_functions.h','disk_structs.h','extent_functions.h','hash.c','inode_functions.h','inode_structs.h','journal_functions.h','journal_structs.h','metadata.c','recovery_functions.h','revoke_functions.h','tag_functions.h','scan_functions.h','revoke_table_functions.h','writer_functions.h')
GENERATORS=('check.py','check_metadata.py','prepare_directory.py','prepare_extents.py','prepare_inode.py','prepare_journal.py','prepared.py')
SOURCES=('fs/ext4/ext4.h','fs/ext4/ext4_extents.h','fs/ext4/hash.c','fs/ext4/super.c','fs/ext4/inode.c','fs/ext4/bitmap.c','fs/ext4/balloc.c','fs/ext4/mballoc.c','fs/ext4/ialloc.c','fs/ext4/orphan.c','fs/ext4/extents.c','fs/ext4/dir.c','fs/ext4/namei.c','fs/jbd2/journal.c','fs/jbd2/commit.c','fs/jbd2/recovery.c','fs/jbd2/revoke.c','include/linux/jbd2.h','lib/crc/crc32-main.c')
RECEIPT='target/ext4-port/prepared.json'

def paths():
    return (['toolchains/ext4/'+name for name in GENERATORS]+
            ['target/ext4-port/'+name for name in OUTPUTS]+
            ['target/ext4-port/source/'+name for name in SOURCES])

def digest(path):
    if path.is_symlink() or not path.is_file():raise ValueError('nonregular ext4 input: '+str(path))
    with path.open('rb') as stream:return hashlib.file_digest(stream,'sha256').hexdigest()

def record(root,source_digests):
    # Only the authenticated archive extraction may supply donor digests.
    for name in SOURCES:
        if digest(root/'target/ext4-port/source'/name)!=source_digests[name]:
            raise ValueError('ext4 donor changed during preparation: '+name)
    data=dict(version=1,linux=VERSION,archive_sha256=ARCHIVE_SHA,
              files={name:digest(root/name) for name in paths()})
    path=root/RECEIPT;temporary=path.with_suffix('.tmp')
    temporary.write_text(json.dumps(data,sort_keys=True,indent=2)+'\n');temporary.replace(path)

def verify(root):
    path=root/RECEIPT
    if path.is_symlink():raise ValueError('symlink ext4 receipt')
    data=json.loads(path.read_text())
    if data.get('version')!=1 or data.get('linux')!=VERSION or data.get('archive_sha256')!=ARCHIVE_SHA:
        raise ValueError('ext4 donor/version mismatch')
    if set(data.get('files',{}))!=set(paths()):raise ValueError('incomplete ext4 preparation inventory')
    for name in paths():
        if digest(root/name)!=data['files'][name]:raise ValueError('stale ext4 preparation: '+name)
    return paths()

if __name__=='__main__':
    try:
        root=Path(sys.argv[1]).resolve()
        for name in [RECEIPT,*verify(root)]:print('cargo:rerun-if-changed='+str(root/name))
    except (ValueError,OSError,KeyError) as error:
        sys.exit(str(error)+'; run scripts/remote.sh ext4-check on the build runner')
