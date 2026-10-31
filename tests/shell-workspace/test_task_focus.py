import sys
from pathlib import Path
import unittest
sys.path.insert(0,str(Path(__file__).resolve().parents[2]/'scripts'))
import shell_stress


def focused(window,view,editor):
    return (f'input-dispatch command=ViewFocus {{ window: Some(WindowId(NodeId({window}))), active: true }} result=Ok(Completed)\n'
            f'editor-snapshot view={view} editor={editor} generation=1 focused=1 selection=0..0 composing=0\n')

def released(window):
    target='None' if window is None else f'Some(WindowId(NodeId({window})))'
    return f'input-dispatch command=ViewPointer {{ window: {target}, kind: 1, x: 1, y: 1 }} result=Ok(Completed)\n'


class QueuedTasks:
    def __init__(self):
        self.active=15;self.pending=None;self.serial=focused(3,1,350)+focused(15,3,1074);self.events=[]
    def click(self,x,y):
        self.events.append('task-click');self.pending=3
    def complete_task(self):
        self.active=self.pending;self.pending=None;self.events.append('native-focus-completed');self.serial+=focused(3,1,350)
    def editor_click(self):
        self.events.append('editor-click');self.serial+=released(self.active)
    def wait(self,name,predicate):
        # Actual task activation is queued; it completes only after the task click.
        self.complete_task()
        if not predicate('current-body-and-overlay',self.serial):raise TimeoutError(name)
        self.events.append('barrier-admitted')


class TaskFocus(unittest.TestCase):
    def test_idempotent_editor_focus_needs_fresh_pointer_not_changed_metadata(self):
        serial=[focused(3,1,350)]
        def click(x,y):serial[0]+=released(3)
        def wait(name,predicate):self.assertTrue(predicate('body-overlay',serial[0]))
        editor=shell_stress.focus_editor('new-coordinate',160,380,1,3,
            text=lambda:serial[0],click=click,wait=wait,admitted=lambda *args:True)
        self.assertEqual(editor,350)
        # No new editor observation was required: only its actual pointer ACK.
        self.assertEqual(serial[0].count('editor-snapshot'),1)

    def test_idempotent_focus_rejects_stale_wrong_target_and_other_current_editor(self):
        for completion,tail,body in [('', '',True),(released(15),'',True),
                (released(3),focused(15,3,1074),True),(released(3),'',False)]:
            serial=[focused(3,1,350)+released(3)]
            def click(x,y):serial[0]+=completion+tail
            def wait(name,predicate):
                if not predicate('body-overlay',serial[0]):raise TimeoutError(name)
            with self.subTest(completion=completion,tail=tail,body=body),self.assertRaises(TimeoutError):
                shell_stress.focus_editor('new-coordinate',160,380,1,3,
                    text=lambda:serial[0],click=click,wait=wait,admitted=lambda *args:body)

    def test_old_order_routes_editor_to_old_secondary_and_is_rejected(self):
        queue=QueuedTasks();before=queue.serial;queue.click(200,20);queue.editor_click();queue.complete_task()
        fresh=queue.serial[len(before):]
        self.assertTrue(shell_stress.focus_ready(fresh,1,3))
        # New primary focus cannot retroactively authorize an old secondary click.
        self.assertFalse(shell_stress.pointer_ready(fresh,1,350,3,prior=before))

    def test_barrier_orders_native_activation_before_editor_click(self):
        queue=QueuedTasks();before=queue.serial
        shell_stress.activate_task('primary',200,1,3,text=lambda:queue.serial,click=queue.click,wait=queue.wait,admitted=lambda *args:True)
        queue.editor_click()
        self.assertTrue(shell_stress.pointer_ready(queue.serial[len(before):],1,350,3,prior=before))
        self.assertEqual(queue.events,['task-click','native-focus-completed','barrier-admitted','editor-click'])

    def test_missing_focus_or_body_proof_blocks_editor_action(self):
        for body in (False,True):
            queue=QueuedTasks()
            def wait(name,predicate):
                if not body:queue.complete_task()
                if not predicate('frame',queue.serial):raise TimeoutError(name)
            with self.assertRaises(TimeoutError):
                shell_stress.activate_task('primary',200,1,3,text=lambda:queue.serial,click=queue.click,wait=wait,admitted=lambda *args:body)
                queue.editor_click()
            self.assertNotIn('editor-click',queue.events)

    def test_focus_view_and_pointer_proofs_fail_closed(self):
        self.assertEqual(shell_stress.window_bindings(focused(3,1,350)+focused(15,3,1074)),{1:3,3:15})
        with self.assertRaisesRegex(ValueError,'ambiguous'):
            shell_stress.window_bindings(focused(3,1,350)+focused(15,1,350))
        for serial in (focused(15,3,1074),focused(3,3,1074),focused(3,1,0),focused(3,1,350)+focused(15,3,1074),focused(3,1,350).replace('Completed','Busy')):
            self.assertFalse(shell_stress.focus_ready(serial,1,3))
        self.assertFalse(shell_stress.pointer_ready('',1,350,3,prior=focused(3,1,350)))
        self.assertFalse(shell_stress.pointer_ready(released(None),1,350,3,prior=focused(3,1,350)))
        self.assertFalse(shell_stress.pointer_ready(released(3),1,350,3,prior=focused(3,1,351)))

if __name__=='__main__':unittest.main()
