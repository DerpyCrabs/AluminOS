import unittest
import guest_timing

class Timing(unittest.TestCase):
    def setUp(self):
        self.action={'trace_sequence_before':1,'trace_sequence_after':6,'view':4,'status':'passed'}
        self.events=[dict(sequence=n,guest_ns=n*1000000,kind=kind,view=view,operation=op,detail=detail) for n,kind,view,op,detail in
            [(2,'input',0,0,1),(3,'operation-start',4,1,1<<32),(4,'paint-ready',4,9,0),(5,'content-ready',4,1,1<<32),(6,'presented',4,9,0)]]
        self.reads=[{'sequence':1,'dropped':0},{'sequence':6,'dropped':0}]
    def test_model_ready_does_not_turn_stale_frame_into_content_ready(self):
        result=guest_timing.summarize(self.action,self.events,self.reads)
        self.assertTrue(result['valid']);self.assertIsNone(result['input_to_visible_ms'])
        self.assertEqual(result['operations'][0]['duration_ms'],2)
        self.assertEqual(result['operations'][0]['after_input_ms'],3)
        self.assertEqual(result['presented_ms'],[4])
    def test_revision_crosses_actual_frame_and_filters_other_views(self):
        self.action['semantic_kind']=1
        frame=self.events[-1];frame.update(kind='content-presented',operation=4)
        self.assertIsNone(guest_timing.presented_after(self.events,1,4,1))
        frame['operation']=5
        self.assertEqual(guest_timing.presented_after(self.events,1,4,1)[1],frame)
        self.assertIsNone(guest_timing.presented_after(self.events,1,9,1))
        self.assertIsNone(guest_timing.presented_after(self.events,1,None,1))
        result=guest_timing.summarize(self.action,self.events,self.reads)
        self.assertEqual(result['input_to_scanout_ms'],4)
        frame['operation']=6 # A watermark cannot refer to itself or the future.
        self.assertIsNone(guest_timing.presented_after(self.events,1,4,1))
    def test_loss_or_failed_oracle_never_produces_measurement(self):
        self.assertFalse(guest_timing.summarize(self.action,self.events[1:],self.reads)['valid'])
        self.reads[-1]['dropped']=1
        self.assertFalse(guest_timing.summarize(self.action,self.events,self.reads)['valid'])
        self.reads[-1]['dropped']=0;self.action['status']='blocked'
        self.assertFalse(guest_timing.summarize(self.action,self.events,self.reads)['valid'])
    def test_drop_at_unchanged_checkpoint_is_not_hidden(self):
        self.reads.insert(1,{'sequence':1,'dropped':1})
        self.reads[-1]['dropped']=1
        self.assertFalse(guest_timing.summarize(self.action,self.events,self.reads)['valid'])
    def test_failure_and_cancel_are_not_success(self):
        for kind in ('operation-error','operation-cancel'):
            self.events[3]['kind']=kind
            result=guest_timing.summarize(self.action,self.events,self.reads)
            self.assertEqual(result['operations'][0]['outcome'],kind)

    def test_previous_frame_between_checkpoint_and_input_does_not_invalidate_action(self):
        self.action['trace_sequence_before']=0
        self.reads[0]['sequence']=0
        self.events.insert(0,dict(sequence=1,guest_ns=1000000,kind='content-presented',view=4,operation=0,detail=0))
        self.action['semantic_kind']=1
        self.events[-1].update(kind='content-presented',operation=5)
        result=guest_timing.summarize(self.action,self.events,self.reads)
        self.assertTrue(result['valid'])
        self.assertEqual(result['input_to_scanout_ms'],4)
        self.assertEqual(result['presented_ms'],[4])

    def test_operation_started_before_input_cannot_complete_this_action(self):
        self.action['trace_sequence_before']=0
        self.reads[0]['sequence']=0
        self.events.insert(0,dict(sequence=1,guest_ns=1000000,kind='operation-start',view=4,operation=1,detail=1<<32))
        self.events[2]['kind']='paint-ready'
        self.action['semantic_kind']=1
        self.events[-1].update(kind='content-presented',operation=5)
        self.assertIsNone(guest_timing.presented_after(self.events,0,4,1))
        result=guest_timing.summarize(self.action,self.events,self.reads)
        self.assertIsNone(result['input_to_scanout_ms'])

class LayoutTiming(unittest.TestCase):
    def test_only_complete_matching_published_transaction_finishes_geometry(self):
        def event(n,kind,view=2,operation=17,detail=0):
            return dict(sequence=n,guest_ns=n*1000000,kind=kind,view=view,operation=operation,detail=detail)
        events=[event(1,'input'),event(2,'layout-begin',detail=1),
            event(3,'layout-window',view=4,operation=(10<<32)|20,detail=(100<<32)|80),
            event(4,'layout-end',detail=4)]
        target={'view':4,'bounds':[10,20,100,80],'focused':4}
        self.assertIsNone(guest_timing.layout_presented_after(events[:-1],0,target))
        self.assertIsNone(guest_timing.layout_presented_after(events[::2],0,target))
        self.assertEqual(guest_timing.layout_presented_after(events,0,target),events[-1])
        self.assertIsNone(guest_timing.layout_presented_after(events,1,target))
        for changed in ({'focused':9},{'view':9},{'bounds':[50,20,100,80]}):
            self.assertIsNone(guest_timing.layout_presented_after(events,0,dict(target,**changed)))
        action=dict(trace_sequence_before=0,trace_sequence_after=4,view=4,status='passed',semantic_layout=target)
        reads=[dict(sequence=n,dropped=0) for n in (0,4)]
        self.assertEqual(guest_timing.summarize(action,events,reads)['input_to_scanout_ms'],3)

if __name__=='__main__':unittest.main()
