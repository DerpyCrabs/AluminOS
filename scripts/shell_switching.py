"""Bounded physical native Alt+Tab replay; no DOM assignment or focus calls."""
import re
import shell_stress

TARGET=r'(?:Some\(WindowId\(NodeId\((\d+)\)\)\)|(None))'
MODIFIERS={'LeftAlt','RightAlt','LeftShift','RightShift'}
OWNED={'Tab','Escape'}


def events(serial):
    """Only completed owner dispatch is an input edge; Busy is not adoption."""
    pattern=rf'input-dispatch command=(ViewFocus \{{ window: {TARGET}, active: (true|false) \}}|ViewKey \{{ window: {TARGET}, key: (\w+), state: (Pressed|Released|Repeat), modifiers: (\d+) \}}) result=Ok\(([^\r\n]+)\)(?=\r?\n|$)'
    for match in re.finditer(pattern,serial):
        command,focus_window,focus_none,active,key_window,key_none,key,state,modifiers,result=match.groups()
        if result=='Busy':continue
        if result!='Completed':raise ValueError('native input did not complete: '+result)
        if active is not None:yield ('focus',int(focus_window) if focus_window else None,active=='true')
        else:yield ('key',int(key_window) if key_window else None,key,state,int(modifiers))


def balanced(serial, initial, expected=None):
    """Strict adopted Alt/Shift pairs before blur; shortcut keys never escape."""
    active=initial;held=set();edges=[]
    for event in events(serial):
        edges.append(event)
        if event[0]=='focus':
            _,window,on=event
            if on:active=window
            else:
                if window!=active:raise ValueError('blur does not name active native target')
                if any(target==window for target,_ in held):raise ValueError('modifier left down across blur')
                active=None
            continue
        _,window,key,state,modifiers=event
        if key in OWNED:raise ValueError('owned shortcut key leaked to a frontend')
        if key not in MODIFIERS:continue
        if window!=active:raise ValueError('modifier edge targets an inactive view')
        identity=(window,key)
        if state=='Pressed':
            if identity in held:raise ValueError('duplicate modifier press')
            held.add(identity)
        elif state=='Released':
            if identity not in held:raise ValueError('unmatched modifier release')
            held.remove(identity)
        elif identity not in held:raise ValueError('modifier repeat without press')
        shift=any(k in ('LeftShift','RightShift') for _,k in held)
        alt=any(k in ('LeftAlt','RightAlt') for _,k in held)
        if bool(modifiers&1)!=shift or bool(modifiers&8)!=alt:raise ValueError('modifier flags disagree with delivered edges')
    if held:raise ValueError('modifier remains pressed')
    if expected is not None:
        from collections import Counter
        counts=Counter((event[2],event[3]) for event in edges if event[0]=='key' and event[2] in MODIFIERS)
        if counts!=expected:raise ValueError('missing or extra adopted modifier edges')
    return edges


def focused(serial, fresh, view, window, editor):
    """Fresh successful native activation plus the actual current editor."""
    if not shell_stress.focus_ready(fresh,view,window):return False
    states=re.findall(r'editor-snapshot view=(\d+) editor=(\d+) generation=\d+ focused=(\d+) selection=\d+\.\.\d+',serial)
    return bool(states and tuple(map(int,states[-1]))==(view,editor,1))


def pointer_completed(serial,window):
    return bool(re.search(rf'input-dispatch command=ViewPointer \{{ window: Some\(WindowId\(NodeId\({window}\)\)\), kind: 2,.*result=Ok\(Completed\)',serial))


def native_failure(serial,stage,diagnose):
    if 'TEST FAIL' in serial or 'VERIFICATION FAILED' in serial:
        diagnose(stage)
        raise RuntimeError(serial[-3000:])


class Replay:
    def __init__(self,views,*,text,key,tap,chord,point,wait,capture,admitted,changed):
        # view -> (observed WindowId, observed editor id, actual body bounds)
        self.views=views;self.text=text;self.send_key=key;self.held=set();self.tap=tap;self.chord=chord;self.point=point
        self.wait=wait;self.capture=capture;self.admitted=admitted;self.changed=changed;self.receipts=[]

    def key(self,code,down):
        if down==(code in self.held):raise ValueError('duplicate down or unmatched physical release: '+code)
        self.send_key(code,down)
        if down:self.held.add(code)
        else:self.held.remove(code)

    def press_tab(self):
        # QMP down is evdev value1, not value2 Repeat. Release an existing
        # Tab before the next physical press while preserving held modifiers.
        if 'tab' in self.held:self.key('tab',False)
        self.key('tab',True)

    def focus(self,label,view,anchor):
        window,editor,_=self.views[view]
        self.wait(label,lambda frame,serial:focused(serial,serial[anchor:],view,window,editor) and self.admitted(frame,serial,view))
        self.receipts.append({'stage':label,'view':view,'window':window,'editor':editor,'serial_anchor':anchor})

    def down_to(self,label,view,key):
        anchor=len(self.text())
        if key=='tab':self.press_tab()
        else:self.key(key,True)
        self.focus(label,view,anchor)

    def edit(self,label,view):
        if self.held:raise ValueError('physical edit requires released shortcut keys')
        window,editor,body=self.views[view]
        # Deliberately no pointer click: the native shortcut must restore the
        # correct focused editor before any physical key is admitted.
        shell_stress.bounded_input(label,view,editor,window,body,text=self.text,capture=self.capture,
            chord=self.chord,tap=self.tap,wait=self.wait,
            admitted=lambda frame,serial:self.admitted(frame,serial,view),changed=self.changed)

    def gesture(self,label,view):
        self.key('alt',True);self.down_to(label,view,'tab');self.key('tab',False);self.key('alt',False)
        self.edit(label+'-physical',view)

    def run(self,primary,secondary):
        anchor=len(self.text());initial=self.views[secondary][0]
        self.gesture('alt-forward',primary)
        self.gesture('alt-successive-return',secondary)
        # Fresh Tab presses cycle while Alt remains physically held.
        self.key('alt',True);self.down_to('alt-held-first',primary,'tab')
        self.down_to('alt-held-next-tab',secondary,'tab')
        self.key('shift',True);self.down_to('alt-held-reverse',primary,'tab')
        self.key('tab',False);self.key('alt',False)
        # Shift is still physically held. Require its restored target key flags
        # and actual value paint before releasing it and doing the finite edit.
        window,editor,body=self.views[primary]
        before=self.capture('alt-shift-input-before.ppm');start=len(self.text());self.tap('x')
        self.wait('alt-shift-physical-input',lambda frame,serial:self.admitted(frame,serial,primary)
            and shell_stress.selection(serial[start:],primary,editor,window,"Us('x')",1)==(2,2)
            and self.changed(before,frame,body))
        self.key('shift',False);self.edit('alt-shift-released-physical',primary)
        self.key('alt',True);self.key('alt_r',True)
        self.down_to('alt-both-first',secondary,'tab');self.key('tab',False);self.key('alt',False)
        self.down_to('alt-right-remains-held',primary,'tab');self.key('tab',False);self.key('alt_r',False)
        self.edit('alt-both-released-physical',primary)
        self.key('alt',True);self.down_to('alt-escape-preview',secondary,'tab')
        self.down_to('alt-escape-origin',primary,'esc');self.key('esc',False)
        self.press_tab();self.key('tab',False);self.key('alt',False)
        self.edit('alt-escape-physical',primary)
        self.key('alt',True);self.down_to('alt-pointer-preview',secondary,'tab')
        start=len(self.text());self.point(160,380)
        self.wait('alt-pointer-cancel',lambda frame,serial:pointer_completed(serial[start:],self.views[secondary][0]) and self.admitted(frame,serial,secondary))
        self.press_tab();self.key('tab',False);self.key('alt',False)
        self.edit('alt-pointer-physical',secondary)
        proof=balanced(self.text()[anchor:],initial,{('LeftAlt',state):6 for state in ('Pressed','Released')}
            | {('RightAlt',state):1 for state in ('Pressed','Released')}
            | {('LeftShift',state):1 for state in ('Pressed','Released')})
        return {'focus_stages':self.receipts,'native_edges':proof,'both_targets_physically_edited':True,'scope':'two-browser physical switching with fresh Tab presses while Alt held; genuine evdev Repeat unqualified; three-window MRU/reverse ordering covered by native Rust fixtures'}

    def reopened(self,primary,retired,new_view,new_binding):
        if new_binding[0]==retired[0] or new_view in self.views:raise ValueError('reopen reused retired native identity')
        self.views[new_view]=new_binding
        anchor=len(self.text());initial=new_binding[0]
        self.gesture('alt-reopen-primary',primary);self.gesture('alt-reopen-new-view',new_view)
        proof=balanced(self.text()[anchor:],initial,{('LeftAlt',state):2 for state in ('Pressed','Released')})
        return {'retired_window':retired[0],'new_view':new_view,'new_window':new_binding[0],'native_edges':proof,'fresh_identity_physically_edited':True}


SOURCE='52aa8d8135d6845a9dd652c0bcf4a48066d896fa'
RUNTIME='cb26a4377a1fe6315e9c70902d36140ffdf5c9586cc6da1e8184a7d66a393411'
ASSETS='4607cb3ddf9872c5f8c17a6703c21fc233045e637e9e764bcb46c2096cf7a401'
FIXTURE='80a80dc488bcb37148b4c1c5eeeddef9972384f519f18ee8f71f8b8ce3cc9c90'


REQUIRED_HELPERS={'scripts/test-shell-workspace.py','scripts/shell_switching.py','scripts/shell_stress.py','scripts/shell_replay.py','scripts/shell_timeout.py','scripts/replay_firmware.py','scripts/test-gpu-mode.py','scripts/shell_oracle.py','tests/shell-replay/mode_oracle.py','tests/shell-layout/suspension_oracle.py','tests/shell-navigation/oracle.py','tests/shell-workspace/oracle.py','tests/shell-workspace/server_oracle.py','tests/desktop-media/native_oracle.py','xtask/https_fixture.py'}

def validate_contract(root,boot,path,expected):
    """A reviewed hash closes this opt-in image/helper set before any process."""
    import hashlib
    import json
    from pathlib import Path
    def digest(file):
        file=Path(file)
        if file.is_symlink() or not file.is_file():raise ValueError('regular pinned input required')
        with file.open('rb') as stream:return hashlib.file_digest(stream,'sha256').hexdigest()
    if not re.fullmatch('[0-9a-f]{64}',expected or '') or digest(path)!=expected:raise ValueError('AltTab contract SHA mismatch')
    contract=json.loads(path.read_text())
    required={'schema','source_commit','idle','runtime_descriptor','assets_manifest','source_manifest','elf','fat_files','runtime_files','helpers','fixture_sha256','external_files','boot_files'}
    if set(contract)!=required or contract['schema']!=1 or contract['source_commit']!=SOURCE or contract['idle']!='legacy':raise ValueError('closed AltTab source/settings required')
    for field,pin in (('runtime_descriptor',RUNTIME),('assets_manifest',ASSETS)):
        row=contract[field]
        if row['sha256']!=pin or digest(row['path'])!=pin:raise ValueError('AltTab '+field+' differs')
    for field in ('source_manifest','elf'):
        row=contract[field]
        if digest(row['path'])!=row['sha256']:raise ValueError('AltTab '+field+' differs')
    names={'kernel','limine.conf','launch-contract','EFI/BOOT/BOOTAA64.EFI','https-root.der','https-nonce','browser-resources.tar'}
    if set(contract['fat_files'])!=names or {str(p.relative_to(boot/'fat')) for p in (boot/'fat').rglob('*') if p.is_file()}!=names|{'boot-time'}:raise ValueError('closed AltTab FAT required')
    if contract['fat_files']['kernel']!=contract['elf']['sha256']:raise ValueError('AltTab ELF/kernel differs')
    for name,sha in contract['fat_files'].items():
        if digest(boot/'fat'/name)!=sha:raise ValueError('AltTab FAT input differs: '+name)
    if not contract['runtime_files'] or any('/' in name or name in ('','.','..') for name in contract['runtime_files']):raise ValueError('flat runtime inputs required')
    runtime_parent=Path(contract['runtime_descriptor']['path']).parent
    if any(not p.is_file() or p.is_symlink() for p in runtime_parent.iterdir()) or {p.name for p in runtime_parent.iterdir()}!=set(contract['runtime_files']):raise ValueError('exact flat runtime file set required')
    for name,sha in contract['runtime_files'].items():
        if digest(Path(contract['runtime_descriptor']['path']).parent/name)!=sha:raise ValueError('AltTab runtime copy differs')

    if set(contract['helpers'])!=REQUIRED_HELPERS:raise ValueError('closed AltTab helper set required')
    for name,sha in contract['helpers'].items():
        if digest(root/name)!=sha:raise ValueError('AltTab helper differs: '+name)
    if contract['fixture_sha256']!=FIXTURE or digest(root/'xtask/https_fixture.py')!=FIXTURE:raise ValueError('AltTab fixture differs')
    if 'command.txt' not in contract['boot_files'] or not any(name.startswith('https/') for name in contract['boot_files']):raise ValueError('closed boot command/fixture required')
    for name,sha in contract['boot_files'].items():
        if name.startswith('/') or '..' in name.split('/') or digest(boot/name)!=sha:raise ValueError('AltTab boot input differs')
    clock=re.findall(r'^window-start=(\d+)$',(boot/'clock-prelaunch.txt').read_text(),re.M)
    raw=(boot/'fat/boot-time').read_bytes()
    if len(clock)!=1 or len(raw)!=8 or int(clock[0])!=int.from_bytes(raw,'little'):raise ValueError('paired owned boot clock required')
    if not contract['external_files']:raise ValueError('closed runtime executable inputs required')
    for name,sha in contract['external_files'].items():
        if digest(name)!=sha:raise ValueError('AltTab executable input differs')
    return contract
