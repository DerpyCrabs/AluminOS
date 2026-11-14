"""Runtime-only fixture and trusted boot request for the shared system image."""
from pathlib import Path
NAME='aluminos-ext4-read-pattern-v1'
MODULE=('    module_path: boot():/ext4-read-diagnostic\n'
        '    module_string: aluminos-ext4-read-diagnostic-v1\n')
def payload():
    return bytes(((i%251)*37+11)%251 for i in range(131101))
def stage_request(esp):
    config=esp/'limine.conf';text=config.read_text()
    if 'aluminos-ext4-read-diagnostic-v1' in text or (esp/'ext4-read-diagnostic').exists():
        raise ValueError('read diagnostic already staged')
    (esp/'ext4-read-diagnostic').write_bytes(b'pattern-v1\n')
    config.write_text(text+MODULE)
def install(image,directory,debug,run):
    # A transaction copy only. Reject an existing reserved path instead of
    # overwriting persistent user data or an earlier failed-run artifact.
    existing=debug(image,'stat /'+NAME)
    if b'Inode:' in existing:raise ValueError('reserved diagnostic path already exists')
    fixture=directory/NAME;fixture.write_bytes(payload())
    script=directory/'ext4-read-fixture.debugfs'
    script.write_text(f'write "{fixture}" /{NAME}\n')
    run('debugfs','-w','-f',str(script),str(image),capture_output=True)
    if debug(image,'cat /'+NAME)!=payload():raise ValueError('diagnostic fixture installation failed')
def retire(image,debug,run):
    if debug(image,'cat /'+NAME)!=payload():raise ValueError('diagnostic fixture changed')
    run('debugfs','-w','-R','rm /'+NAME,str(image),capture_output=True)
    if b'Inode:' in debug(image,'stat /'+NAME):raise ValueError('diagnostic fixture was not removed')
def validate(serial):
    import re
    rows=[line for line in serial.splitlines() if line.startswith('AluminOS: browser-native ext4-smp-read ')]
    match=re.fullmatch(r'AluminOS: browser-native ext4-smp-read result=PASS clients=2 homes=0x([0-9a-f]+) joined=2',rows[0]) if len(rows)==1 else None
    if match is None or int(match[1],16).bit_count()<2:
        raise ValueError('concurrent client read diagnostic did not pass')
