"""Reserved benchmark directory, installed only in an owned root transaction."""
import re

PATH='/native/quake-benchmark'

def install(image,debug,run):
    if b'Inode:' in debug(image,'stat '+PATH):
        raise ValueError('reserved benchmark profile already exists')
    if b'Type: directory' not in debug(image,'stat /native'):
        raise ValueError('native parent is not a directory')
    for command in ('mkdir '+PATH, 'set_inode_field '+PATH+' uid 1000',
                    'set_inode_field '+PATH+' gid 1000',
                    'set_inode_field '+PATH+' mode 040700'):
        run('debugfs','-w','-R',command,str(image),capture_output=True)
    info=debug(image,'stat '+PATH)
    if not all(re.search(pattern,info) for pattern in
               (rb'Type: directory',rb'Mode:\s+0700',rb'User:\s+1000',rb'Group:\s+1000')):
        raise ValueError('benchmark profile installation failed')

def retire(image,debug,run):
    # Inspect the entire bounded tree before issuing any destructive command.
    commands=[];count=0
    def visit(path,depth):
        nonlocal count
        if depth>8:raise ValueError('benchmark profile too deep')
        info=debug(image,'stat '+path)
        if b'Type: directory' not in info:raise ValueError('benchmark directory changed')
        rows=debug(image,'ls -p '+path).decode('ascii').splitlines()
        for row in rows:
            if not row:continue
            match=re.fullmatch(r'/(\d+)/(\d+)/(\d+)/(\d+)/([^/]+)/([^/]*)/',row)
            if not match:raise ValueError('invalid benchmark directory entry')
            inode,mode,uid,gid,name,size=match.groups()
            if name in ('.','..'):continue
            if not re.fullmatch(r'[A-Za-z0-9_][A-Za-z0-9_.-]{0,127}',name):
                raise ValueError('unsafe benchmark name')
            count+=1
            if count>4096:raise ValueError('benchmark profile too large')
            child=path+'/'+name;kind=int(mode,8)&0o170000
            if kind==0o040000:visit(child,depth+1)
            elif kind==0o100000:
                stat=debug(image,'stat '+child)
                if not re.search(rb'Links:\s+1\b',stat):raise ValueError('linked benchmark file')
                commands.append('rm '+child)
            else:raise ValueError('unsupported benchmark entry')
        commands.append('rmdir '+path)
    visit(PATH,0)
    for command in commands:
        run('debugfs','-w','-R',command,str(image),capture_output=True)
    if b'Inode:' in debug(image,'stat '+PATH):raise ValueError('benchmark profile removal failed')
