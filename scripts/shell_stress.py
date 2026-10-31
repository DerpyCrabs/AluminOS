"""Finite physical editor stimulus for the native workspace replay."""
import re


def selection(serial, view, editor, window, key, modifiers, *, prior=''):
    """Require the current editor and its real native key release completion."""
    completed=(rf'input-dispatch command=ViewKey \{{ window: Some\(WindowId\(NodeId\({window}\)\)\), '
               rf'key: {re.escape(key)}, state: Released, modifiers: {modifiers} \}} result=Ok\(Completed\)')
    if not re.search(completed,serial):return None
    snapshots=re.findall(rf'editor-snapshot view={view} editor=(\d+) generation=\d+ focused=(\d+) selection=(\d+)\.\.(\d+)',prior+serial)
    if not snapshots:return None
    actual,focused,start,end=map(int,snapshots[-1])
    return (start,end) if actual==editor and focused==1 else None


def bounded_input(label, view, editor, window, bounds, *, text, capture, chord, tap, wait, admitted, changed):
    """After focus admission, prove clear and one visible c through physical keys.

    Seed only a genuinely empty full selection, so clearing also changes rendered
    values on the first iteration. No DOM assignment, text cap or retry is used.
    """
    def select_all(stage):
        # observe_editor suppresses identical snapshots. An empty Ctrl+A may
        # retain the post-focus snapshot; its key ACK must still be fresh.
        prior=text();anchor=len(prior);chord('ctrl','a');found=[None]
        def ready(frame,serial):
            found[0]=selection(serial[anchor:],view,editor,window,"Us('a')",4,prior=prior)
            return admitted(frame,serial) and found[0] is not None and found[0][0]==0
        wait(stage,ready)
        return found[0]

    def physical_change(stage, key, native_key, expected):
        before=capture(stage+'-before.ppm');anchor=len(text());tap(key)
        wait(stage,lambda frame,serial:admitted(frame,serial)
            and selection(serial[anchor:],view,editor,window,native_key,0)==expected
            and changed(before,frame,bounds))

    if select_all(label+'-selected')==(0,0):
        physical_change(label+'-seeded','c',"Us('c')",(1,1))
        select_all(label+'-seed-selected')
    physical_change(label+'-cleared','backspace','Backspace',(0,0))
    physical_change(label+'-input','c',"Us('c')",(1,1))


def window_bindings(serial):
    """Bind observed view identities to completed native focus, never task indices."""
    active=None;bindings={}
    for line in serial.splitlines():
        focus=re.search(r'input-dispatch command=ViewFocus \{ window: (?:Some\(WindowId\(NodeId\((\d+)\)\)\)|(None)), active: (true|false) \} result=Ok\(Completed\)',line)
        if focus:
            window=int(focus[1]) if focus[1] else None
            if focus[3]=='true':active=window
            elif active==window:active=None
        snapshot=re.search(r'editor-snapshot view=(\d+) editor=(\d+) generation=\d+ focused=1 selection=\d+\.\.\d+',line)
        if snapshot and active is not None and int(snapshot[2]):
            view=int(snapshot[1])
            if (view in bindings and bindings[view]!=active
                or any(other!=view and window==active for other,window in bindings.items())):
                raise ValueError('ambiguous native focus/view association')
            bindings[view]=active
    return bindings


def focus_ready(serial,view,window):
    """Fresh completed activation plus the actual target view's current focus."""
    focus=list(re.finditer(r'input-dispatch command=ViewFocus \{ window: (?:Some\(WindowId\(NodeId\((\d+)\)\)\)|(None)), active: (true|false) \} result=Ok\(Completed\)',serial))
    if not focus:return False
    last=focus[-1]
    if last[1]!=str(window) or last[3]!='true':return False
    snapshots=re.findall(r'editor-snapshot view=(\d+) editor=(\d+) generation=\d+ focused=(\d+) selection=\d+\.\.\d+',serial[last.end():])
    return bool(snapshots and int(snapshots[-1][0])==view and int(snapshots[-1][1])>0 and snapshots[-1][2]=='1')


def activate_task(label,task_x,view,window,*,text,click,wait,admitted):
    anchor=len(text());click(task_x,20)
    wait(label,lambda frame,serial:focus_ready(serial[anchor:],view,window) and admitted(frame,serial))


def pointer_ready(serial,view,editor,window,*,prior=''):
    releases=re.findall(r'input-dispatch command=ViewPointer \{ window: (?:Some\(WindowId\(NodeId\((\d+)\)\)\)|(None)), kind: 1,.*result=Ok\(Completed\)',serial)
    if not releases or releases[-1][0]!=str(window):return False
    snapshots=re.findall(rf'editor-snapshot view={view} editor=(\d+) generation=\d+ focused=(\d+) selection=\d+\.\.\d+',prior+serial)
    return bool(snapshots and int(snapshots[-1][0])==editor and snapshots[-1][1]=='1')


def focus_editor(label,x,y,view,window,*,text,click,wait,admitted):
    """Admit an idempotent click by its fresh target completion, not a change.

    Native editor observations coalesce unchanged metadata. The latest focused
    editor may therefore precede this click; its target pointer ACK must not.
    """
    prior=text();anchor=len(prior);click(x,y);found=[None]
    def ready(frame,serial):
        snapshots=re.findall(r'editor-snapshot view=(\d+) editor=(\d+) generation=\d+ focused=(\d+) selection=\d+\.\.\d+',serial)
        if not snapshots:return False
        actual,editor,focused=map(int,snapshots[-1])
        if actual!=view or not editor or focused!=1:return False
        if not pointer_ready(serial[anchor:],view,editor,window,prior=prior):return False
        if not admitted(frame,serial):return False
        found[0]=editor;return True
    wait(label,ready)
    return found[0]
