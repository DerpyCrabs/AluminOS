import sys
from pathlib import Path
import unittest
sys.path.insert(0,str(Path(__file__).resolve().parents[2]/'scripts'))
import shell_switching as switch


def focus(window,on=True):
    target='None' if window is None else f'Some(WindowId(NodeId({window})))'
    return f'input-dispatch command=ViewFocus {{ window: {target}, active: {str(on).lower()} }} result=Ok(Completed)\n'


def key(window,key,state,mods,result='Completed'):
    target='None' if window is None else f'Some(WindowId(NodeId({window})))'
    return f'input-dispatch command=ViewKey {{ window: {target}, key: {key}, state: {state}, modifiers: {mods} }} result=Ok({result})\n'


def editor(view=1,identity=77,focused=1):
    return f'editor-snapshot view={view} editor={identity} generation=8 focused={focused} selection=1..1 composing=0\n'


class Switching(unittest.TestCase):
    def test_successful_modifier_pair_precedes_focus_and_late_shift_repress_is_balanced(self):
        serial=key(15,'LeftAlt','Pressed',8)+key(15,'RightAlt','Pressed',8)
        serial+=key(15,'LeftAlt','Released',8)+key(15,'RightAlt','Released',0)
        serial+=focus(15,False)+focus(3)+key(3,'LeftShift','Pressed',1)+key(3,'LeftShift','Released',0)
        self.assertEqual(len(switch.balanced(serial,15)),8)
        # Busy retry is not another adopted edge.
        self.assertEqual(len(switch.balanced(key(15,'LeftAlt','Pressed',8,'Busy')+serial,15)),8)

    def test_missing_expected_modifier_pairs_cannot_pass_an_empty_trace(self):
        with self.assertRaisesRegex(ValueError,'missing or extra'):
            switch.balanced('',15,{('LeftAlt','Pressed'):1,('LeftAlt','Released'):1})

    def test_edge_or_owner_mutations_fail_closed(self):
        normal=key(15,'LeftAlt','Pressed',8)+key(15,'LeftAlt','Released',0)+focus(15,False)+focus(3)
        mutations=[key(15,'LeftAlt','Released',0),key(15,'LeftAlt','Repeat',8),
            normal+key(3,'LeftShift','Pressed',1),normal+key(15,'LeftShift','Pressed',1),
            key(15,'LeftAlt','Pressed',0)+key(15,'LeftAlt','Released',0),
            key(15,'LeftAlt','Pressed',8)*2+key(15,'LeftAlt','Released',0),
            key(15,'LeftAlt','Pressed',8)+focus(15,False)+focus(3)+key(15,'LeftAlt','Released',0),
            normal+focus(15,False),key(15,'LeftAlt','Pressed',8,'Rejected(1)')]
        for serial in mutations:
            with self.subTest(serial=serial),self.assertRaises(ValueError):switch.balanced(serial,15)

    def test_owned_tab_and_escape_edges_never_reach_any_frontend(self):
        for target in (15,3,None):
            for name in ('Tab','Escape'):
                for state in ('Pressed','Released','Repeat'):
                    with self.subTest(target=target,name=name,state=state),self.assertRaisesRegex(ValueError,'shortcut'):
                        switch.balanced(key(target,name,state,0),target)

    def test_fresh_completed_focus_and_current_correct_editor_are_both_required(self):
        fresh=focus(15,False)+focus(3)+editor()
        self.assertTrue(switch.focused(fresh,fresh,1,3,77))
        for actual,current,view,window,identity in [('',fresh,1,3,77),
            (fresh.replace('Completed','Busy'),fresh,1,3,77),
            (fresh,fresh+editor(3,88),1,3,77),(fresh,fresh+editor(focused=0),1,3,77),
            (fresh,fresh,3,3,77),(fresh,fresh,1,15,77),(fresh,fresh,1,3,78),
            (fresh+focus(15),fresh+focus(15),1,3,77)]:
            self.assertFalse(switch.focused(current,actual,view,window,identity))

    def test_focus_barrier_blocks_physical_editor_keys_without_current_render_proof(self):
        for body,actual in ((False,focus(3)+editor()),(True,focus(15)+editor(3,88))):
            serial=[actual];keys=[]
            def wait(label,predicate):
                if not predicate('frame',serial[0]):raise TimeoutError(label)
            replay=switch.Replay({1:(3,77,[0,76,512,692])},text=lambda:serial[0],key=lambda *v:keys.append(v),
                tap=None,chord=None,point=None,wait=wait,capture=None,admitted=lambda *args:body,changed=None)
            with self.assertRaises(TimeoutError):replay.gesture('new-focus',1)
            self.assertEqual(keys,[('alt',True),('tab',True)])

    def test_driver_decode_matches_the_pinned_guest_source(self):
        import hashlib
        source=Path(__file__).resolve().parents[2]/'drivers/virtio/src/input.rs'
        self.assertEqual(hashlib.sha256(source.read_bytes()).hexdigest(),'b0487086c8b2429106eea3cced873cce92aff0a923b59ba695c5540df0d6add9')

    def test_next_tab_releases_only_tab_and_preserves_held_alt_and_shift(self):
        keys=[]
        replay=switch.Replay({},text=lambda:'',key=lambda *event:keys.append(event),tap=None,chord=None,
            point=None,wait=None,capture=None,admitted=None,changed=None)
        replay.key('alt',True);replay.press_tab();replay.key('shift',True);replay.press_tab()
        self.assertEqual(keys,[('alt',True),('tab',True),('shift',True),('tab',False),('tab',True)])
        self.assertEqual(replay.held,{'alt','tab','shift'})
        with self.assertRaisesRegex(ValueError,'duplicate down'):replay.key('tab',True)
        self.assertEqual(len(keys),5)
        with self.assertRaisesRegex(ValueError,'released shortcut'):replay.edit('blocked',1)

    def test_native_fatal_captures_live_diagnostics_before_teardown(self):
        calls=[]
        switch.native_failure('healthy','stage',calls.append);self.assertEqual(calls,[])
        with self.assertRaisesRegex(RuntimeError,'TEST FAIL'):
            switch.native_failure('TEST FAIL native fault','stage',calls.append)
        self.assertEqual(calls,['stage'])

    def test_reopened_identity_must_be_fresh(self):
        replay=switch.Replay({1:(3,77,[]),3:(15,88,[])},text=None,key=None,tap=None,chord=None,point=None,wait=None,capture=None,admitted=None,changed=None)
        for view,binding in ((3,(16,90,[])),(4,(15,90,[]))):
            with self.assertRaisesRegex(ValueError,'retired native identity'):replay.reopened(1,(15,88,[]),view,binding)

    def test_pointer_cancel_requires_current_native_target_completion(self):
        serial='input-dispatch command=ViewPointer { window: Some(WindowId(NodeId(15))), kind: 2, x: 10, y: 20 } result=Ok(Completed)\n'
        self.assertTrue(switch.pointer_completed(serial,15))
        for text in ('',serial.replace('kind: 2','kind: 1'),serial.replace('Completed','Busy')):self.assertFalse(switch.pointer_completed(text,15))
        self.assertFalse(switch.pointer_completed(serial,3))


if __name__=='__main__':unittest.main()
