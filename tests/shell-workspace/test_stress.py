import sys
from pathlib import Path
import unittest
sys.path.insert(0,str(Path(__file__).resolve().parents[2]/'scripts'))
import shell_stress


def proof(key='Us(\'a\')',modifiers=4,selected=(0,3),view=3,editor=77,window=15,focused=1):
    return (f'input-dispatch command=ViewKey {{ window: Some(WindowId(NodeId({window}))), key: {key}, state: Released, modifiers: {modifiers} }} result=Ok(Completed)\n'
            f'editor-snapshot view={view} editor={editor} generation=9 focused={focused} selection={selected[0]}..{selected[1]} composing=0\n')


class PhysicalEditor:
    def __init__(self,value,paint=True,admit=True):
        self.value=value;self.range=(0,0);self.serial='editor-snapshot view=3 editor=77 generation=9 focused=1 selection=0..0 composing=0\n';self.events=[];self.paint=paint;self.admit=admit
    def capture(self,name):return self.value[:24] if self.paint else 'unpainted'
    def chord(self,modifier,key):
        assert (modifier,key)==('ctrl','a');self.events.append('select');self.range=(0,len(self.value));self.serial+=proof(selected=self.range)
    def tap(self,key):
        self.events.append(key)
        if key=='backspace':self.value='';self.range=(0,0)
        else:
            assert key=='c';self.value='c';self.range=(1,1)
        self.serial+=proof('Backspace' if key=='backspace' else "Us('c')",0,self.range)
    def wait(self,name,predicate):
        if not predicate(self.capture(name),self.serial):raise TimeoutError(name)
    def run(self):
        shell_stress.bounded_input('cycle-test',3,77,15,[512,76,512,692],
            text=lambda:self.serial,capture=self.capture,chord=self.chord,tap=self.tap,wait=self.wait,
            admitted=lambda *args:self.admit,changed=lambda before,after,bounds:before!=after)


class Stress(unittest.TestCase):
    def test_nonempty_clipped_prefix_is_cleared_then_visibly_replaced(self):
        editor=PhysicalEditor('c'*200)
        # This is the observed failure: another c does not alter the visible prefix.
        self.assertEqual(editor.capture('before'),('c'*201)[:24])
        editor.run();self.assertEqual(editor.value,'c');self.assertEqual(editor.events,['select','backspace','c'])

    def test_empty_full_selection_is_seeded_once_before_clear(self):
        editor=PhysicalEditor('');editor.run()
        self.assertEqual(editor.events,['select','c','select','backspace','c'])
        editor.run();self.assertEqual(editor.events[-3:],['select','backspace','c'])

    def test_deduplicated_empty_selection_still_requires_fresh_select_ack(self):
        class DeduplicatedEmpty(PhysicalEditor):
            def chord(self,modifier,key):
                if not self.value:
                    self.events.append('select');self.range=(0,0)
                    self.serial+=proof(selected=self.range).splitlines()[0]+'\n'
                else:super().chord(modifier,key)
        editor=DeduplicatedEmpty('');editor.run()
        self.assertEqual(editor.events,['select','c','select','backspace','c'])
        prior=proof(selected=(0,0))
        self.assertIsNone(shell_stress.selection('',3,77,15,"Us('a')",4,prior=prior))

    def test_editor_window_key_and_focus_proofs_fail_closed(self):
        self.assertEqual(shell_stress.selection(proof(),3,77,15,"Us('a')",4),(0,3))
        for text in (proof(view=1),proof(editor=78),proof(window=3),proof(focused=0),proof(modifiers=0),proof().replace('Completed','Busy'),proof().replace('Released','Pressed')):
            self.assertIsNone(shell_stress.selection(text,3,77,15,"Us('a')",4))
        self.assertIsNone(shell_stress.selection('',3,77,15,"Us('a')",4))

    def test_missing_paint_or_body_admission_stops_before_next_action(self):
        editor=PhysicalEditor('long text',paint=False)
        with self.assertRaisesRegex(TimeoutError,'cleared'):editor.run()
        self.assertEqual(editor.events,['select','backspace'])
        editor=PhysicalEditor('long text',admit=False)
        with self.assertRaisesRegex(TimeoutError,'selected'):editor.run()
        self.assertEqual(editor.events,['select'])

    def test_real_clear_and_typed_selection_are_required_after_paint(self):
        for broken_key,stage in (('backspace','cleared'),('c','input')):
            class WrongSelection(PhysicalEditor):
                def tap(self,key):
                    super().tap(key)
                    if key==broken_key:self.serial+=proof('Backspace' if key=='backspace' else "Us('c')",0,(2,2))
            editor=WrongSelection('long text')
            with self.assertRaisesRegex(TimeoutError,stage):editor.run()
            self.assertEqual(editor.events,['select','backspace'] if broken_key=='backspace' else ['select','backspace','c'])

    def test_historical_key_ack_cannot_admit_new_clear(self):
        class MissingAck(PhysicalEditor):
            def tap(self,key):
                anchor=len(self.serial);super().tap(key);self.serial=self.serial[:anchor]
        editor=MissingAck('long text')
        editor.serial=proof('Backspace',0,(0,0))
        with self.assertRaisesRegex(TimeoutError,'cleared'):editor.run()
        self.assertEqual(editor.events,['select','backspace'])

if __name__=='__main__':unittest.main()
