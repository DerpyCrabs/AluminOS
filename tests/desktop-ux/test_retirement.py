"""Focused controls for ordinary browser retirement and primary survival."""
from types import SimpleNamespace
import unittest
import flow
import oracle

BOUNDS=(19,59,602,497)
FOCUS='input-dispatch command=ViewFocus { window: Some(WindowId(NodeId(3))), active: true } result=Ok(Completed)\n'
RESIZE='input-dispatch command=ViewResize { window: WindowId(NodeId(3)), width: 602, height: 461 } result=Ok(Completed)\n'
RELEASE='input-dispatch command=ViewPointer { window: Some(WindowId(NodeId(3))), kind: 1, x: 84, y: 285, button: 1, buttons: 0, modifiers: 0, dx: 0, dy: 0 } result=Ok(Completed)\n'
ADDRESS="input-dispatch command=ViewKey { window: None, key: Us('l'), state: Released, modifiers: 0 } result=Ok(Completed)\neditor-snapshot view=2 editor=7 generation=8 focused=1 selection=0..29 composing=0\n"

def scene(color=b'\xb4\x32\x46'):
    width,height=640,600;pixels=bytearray(b'\x18\x1c\x26'*(width*height))
    def fill(x,y,w,h,rgb):
        for row in range(y,y+h):pixels[(row*width+x)*3:(row*width+x+w)*3]=rgb*w
    fill(20,60,600,36,b'\x37\x7a\xbe');fill(*oracle.body_bounds(BOUNDS),b'\xe4\xed\xf5')
    fill(43,420,300,90,color);fill(602,538,18,18,b'\x25\x3b\x56')
    return width,height,bytes(pixels)

def proofs(frame,view=1,region=None):
    lines=[]
    for kind,identity,regions in [('body',view,[region or oracle.body_bounds(BOUNDS)]),('overlay',2,[(0,0,640,40)])]:
        value,count=oracle.fingerprint(frame,regions)
        lines.append(f'shell-{kind} view={identity} source={value:016x} output={value:016x} samples={count} nonuniform=true regions={regions}')
    return '\n'.join(lines)+'\n'

def chain(view=15,requests=0):
    return (f'Shell retirement cancel view={view} requests={requests} controllers=0\n'
            f'Shell retirement collected view={view}\nShell retirement barrier view={view}\n'
            f'AluminOS: browser-native shell-closed view={view} proof=1\n')

class Retirement(unittest.TestCase):
    def test_actual_close_requires_fresh_ordered_chain_before_forgetting_window(self):
        old=chain();new=old+chain();instance=flow.Flow.__new__(flow.Flow)
        instance.windows={15:{'role':'browser','bounds':BOUNDS}};instance.order=[15];instance.uncertain=set();instance.retired=set()
        instance.s=SimpleNamespace(serial=lambda:old);instance.focus=lambda view:None;events=[];instance.click=lambda *p:events.append(p)
        def wait(label,predicate):
            # The old predicate accepted old shell-closed; the fixed close may
            # not forget a live identity or advance input on that evidence.
            self.assertFalse(predicate(None,old,''));self.assertIn(15,instance.windows)
            proof=predicate(None,new,'');self.assertTrue(proof);return None,1,proof
        instance.wait=wait
        result=instance.close(15);self.assertEqual(result['view'],15);self.assertNotIn(15,instance.windows)
        self.assertEqual(events,[(BOUNDS[0]+BOUNDS[2]-20,BOUNDS[1]+18)])
    def test_zero_outstanding_is_valid_but_wrong_order_wrong_view_and_partial_are_not(self):
        self.assertTrue(flow.Flow._browser_retired(chain(),15,0))
        self.assertTrue(flow.Flow._browser_retired(chain(requests=4),15,0))
        good=chain();lines=good.splitlines(True)
        for bad in [chain(16),good[:good.index('Shell retirement collected')],''.join(lines[1:]),
                    ''.join([lines[0],lines[2],lines[1],lines[3]]),good.replace('proof=1','proof=2'),
                    good.replace('shell-closed view=15 proof=1','derp-native closed view=15 result=Ok(())')]:
            with self.subTest(bad=bad):self.assertFalse(flow.Flow._browser_retired(bad,15,0))
        self.assertFalse(flow.Flow._browser_retired(good,15,len(good)))
        retry=lines[0]+lines[1]+lines[1]+lines[2]+lines[3]
        self.assertTrue(flow.Flow._browser_retired(retry,15,0))
    def test_primary_uses_boot_window_and_current_measured_owned_body_and_chrome(self):
        frame=scene();serial='shell-start status=0\n'+FOCUS+RESIZE+proofs(frame)
        instance=flow.Flow.__new__(flow.Flow);instance.windows={};instance.order=[]
        def wait(label,predicate,timeout):return frame,12,predicate(frame,serial,'')
        instance.wait=wait;identity=instance.admit_primary()
        self.assertEqual((identity['view'],identity['native_window'],identity['role']),(1,3,'browser'))
        self.assertEqual(identity['bounds'],BOUNDS);self.assertEqual(instance.order,[1])
        for bad in [serial.replace('NodeId(3)','NodeId(9)',1),serial.replace('width: 602','width: 601'),
                    serial.replace('shell-body view=1','shell-body view=2'),serial.replace('shell-overlay view=2','shell-overlay view=1')]:
            def reject(label,predicate,timeout):
                self.assertFalse(predicate(frame,bad,''));raise TimeoutError('unqualified primary')
            instance.wait=reject
            with self.subTest(bad=bad),self.assertRaises(TimeoutError):instance.admit_primary()
        for extra in ['shell-created id=2 view=3\n','derp-native launch view=3 status=0 producer=1 app=2 reopen=false\n']:
            instance.wait=lambda label,predicate,timeout:predicate(frame,serial+extra,'')
            with self.assertRaisesRegex(RuntimeError,'precede managed'):instance.admit_primary()
        self.assertFalse(flow.Flow._primary_owned(scene(b'\x1e\xa0\x50'),serial,3,BOUNDS))
        self.assertFalse(flow.Flow._primary_owned(frame,serial,3,(20,*BOUNDS[1:])))
        wrong=FOCUS+proofs(frame,region=(0,0,640,40))
        self.assertFalse(flow.Flow._primary_owned(frame,wrong,3,BOUNDS))
        self.assertFalse(flow.Flow._primary_owned(frame,FOCUS+proofs(frame,region=(43,420,300,90)),3,BOUNDS))
        shell_focus='input-dispatch command=ViewFocus { window: None, active: true } result=Ok(Completed)\n'
        self.assertTrue(flow.Flow._primary_owned(frame,serial+shell_focus,3,BOUNDS,False))
        self.assertFalse(flow.Flow._primary_owned(frame,serial+shell_focus,3,BOUNDS))
        self.assertFalse(flow.Flow._primary_owned(frame,serial+FOCUS.replace('NodeId(3)','NodeId(9)'),3,BOUNDS,False))
    def test_primary_input_requires_real_navigation_release_and_changed_owned_panel(self):
        blank,red,green=scene(b'\xe4\xed\xf5'),scene(),scene(b'\x1e\xa0\x50');instance=flow.Flow.__new__(flow.Flow)
        instance.windows={1:{'role':'browser','bounds':BOUNDS,'native_window':3}};instance.frame=blank
        uniform=proofs(blank).replace('nonuniform=true','nonuniform=false',1)
        serial=[FOCUS+uniform];instance.s=SimpleNamespace(serial=lambda:serial[0]);events=[]
        instance.focus=lambda view:events.append(('focus',view));instance.chord=lambda *keys:events.append(('chord',keys))
        instance.type=lambda text:events.append(('type',text));instance.key=lambda key:events.append(('key',key));instance.click=lambda *p:events.append(('click',p))
        def wait(label,predicate):
            if label=='primary-address-focus':
                self.assertFalse(predicate(blank,serial[0],''));serial[0]+=ADDRESS
                self.assertFalse(predicate(blank,serial[0].replace('focused=1','focused=0'),''))
            self.assertTrue(predicate(blank,serial[0],''));return blank,1,True
        instance.wait=wait
        def action(name,view,send,predicate):
            if name=='primary-button-input':serial[0]+=RELEASE
            instance.action_serial_offset=len(serial[0]);send()
            if name=='primary-https-navigation':
                self.assertFalse(predicate(blank,serial[0],'GET /assets/desktop-ux.html status=200'))
                navigated=serial[0]+'Shell browser navigate view=1 status=0\n'
                with self.assertRaises(ValueError):predicate(blank,navigated+uniform,'GET /assets/desktop-ux.html status=200')
                with self.assertRaises(ValueError):predicate(red,navigated+proofs(red).replace('nonuniform=true','nonuniform=false',1),'GET /assets/desktop-ux.html status=200')
                serial[0]=navigated+proofs(red)
                self.assertFalse(predicate(red,serial[0],''));frame=red
            else:
                self.assertFalse(predicate(green,serial[0],''))
                old=serial[0];serial[0]+=FOCUS+RELEASE+proofs(green)
                self.assertFalse(predicate(green,old+FOCUS+RELEASE.replace('NodeId(3)','NodeId(9)')+proofs(green),''))
                with self.assertRaises(ValueError):predicate(red,old+FOCUS+RELEASE+proofs(red),'')
                with self.assertRaises(ValueError):predicate(blank,old+FOCUS+RELEASE+uniform,'')
                with self.assertRaises(ValueError):predicate(green,old+FOCUS+RELEASE+proofs(green).replace('nonuniform=true','nonuniform=false',1),'')
                frame=green
            self.assertTrue(predicate(frame,serial[0],'GET /assets/desktop-ux.html status=200'))
            instance.frame=frame;return {'passed':name}
        instance.action=action;result=instance.primary_input()
        self.assertEqual(result['view'],1);self.assertIn(('click',(103,380)),events)
        self.assertIn(('type','https://aluminos.test/assets/desktop-ux.html'),events)
    def test_uniform_focus_proves_ownership_only_and_keeps_latest_identity_guards(self):
        blank=scene(b'\xe4\xed\xf5');serial=FOCUS+proofs(blank)
        serial=serial.replace('nonuniform=true','nonuniform=false',1)
        self.assertTrue(flow.Flow._primary_owned(blank,serial,3,BOUNDS))
        with self.assertRaises(ValueError):oracle.attest(blank,serial,1)
        for bad in [serial.replace('shell-body view=1','shell-body view=2'),serial.replace('samples=64','samples=63',1),
                    serial+FOCUS.replace('NodeId(3)','NodeId(9)'),serial.replace('shell-overlay view=2','shell-overlay view=1')]:
            with self.subTest(bad=bad):self.assertFalse(flow.Flow._primary_owned(blank,bad,3,BOUNDS))
        self.assertFalse(flow.Flow._primary_owned(scene(),serial,3,BOUNDS))
        proof=oracle.latest_proof(proofs(blank),1)
        bad=serial.replace(f'output={proof["output"]:016x}','output=0000000000000000',1)
        self.assertFalse(flow.Flow._primary_owned(blank,bad,3,BOUNDS))
    def test_missing_primary_or_failed_retirement_cannot_send_subsequent_input(self):
        instance=flow.Flow.__new__(flow.Flow);instance.windows={2:{'role':'browser'},3:{'role':'browser'}}
        instance.chord=lambda *args:self.fail('no primary input admitted')
        with self.assertRaisesRegex(ValueError,'not admitted'):instance.primary_input()
        instance.windows={15:{'role':'browser','bounds':BOUNDS}};instance.order=[15];instance.retired=set();instance.focus=lambda view:None
        instance.s=SimpleNamespace(serial=lambda:'');instance.click=lambda *args:None
        def fail(label,predicate):
            self.assertFalse(predicate(None,chain()[:chain().index('Shell retirement collected')],''));raise TimeoutError('retirement incomplete')
        instance.wait=fail
        with self.assertRaises(TimeoutError):
            instance.close(15);self.fail('failed close advanced to primary input')
        self.assertIn(15,instance.windows);self.assertEqual(instance.retired,set())
    def test_panel_rejects_blank_wrong_color_partial_or_displaced_pixels(self):
        self.assertEqual(flow.Flow._browser_panel(scene(),oracle.body_bounds(BOUNDS),b'\xb4\x32\x46'),(43,420,300,90))
        for frame in [scene(b'\x1e\xa0\x50'),scene(b'\xe4\xed\xf5')]:
            with self.assertRaises(ValueError):flow.Flow._browser_panel(frame,oracle.body_bounds(BOUNDS),b'\xb4\x32\x46')
        width,height,pixels=scene();bad=bytearray(pixels);at=(420*width+43)*3;bad[at:at+3]=b'\0\0\0'
        with self.assertRaises(ValueError):flow.Flow._browser_panel((width,height,bytes(bad)),oracle.body_bounds(BOUNDS),b'\xb4\x32\x46')

if __name__=='__main__':unittest.main()
