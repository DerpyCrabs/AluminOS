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
