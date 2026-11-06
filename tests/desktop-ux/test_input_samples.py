import unittest
from input_samples import summarize

class InputSamples(unittest.TestCase):
    def rows(self):
        return [dict(sequence=i+1,kind=k,guest_ns=t,operation=op,detail=d,view=0)
                for i,(k,t,op,d) in enumerate([
                    ('input',100,0,4),('input-routed',110,100,1),('input-rendered',130,100,0),
                    ('scanout-stage-start',135,7,0),('scanout-begun',150,7,999999999),('input-finished',160,100,1)])]
    def test_correlates_real_transaction_without_mixing_gpu_clock(self):
        r=summarize(self.rows());self.assertFalse(r['incomplete'])
        self.assertEqual(r['frames'][0],dict(input_sequence=1,frame=7,route_ns=10,render_ns=20,
                                          prepare_ns=5,publish_ns=20,poll_to_observed_scanout_ns=50,service_ns=60))
    def test_gpu_input_matches_gpu_capture_not_low_level_flip_duplicate(self):
        rows=self.rows()
        rows[3]['kind']='gpu-capture-start';rows[4]['kind']='gpu-presented'
        rows.insert(4,dict(rows[4],kind='scanout-begun'))
        rows.insert(4,dict(rows[4],kind='gpu-capture-start',view=1))
        rows.insert(5,dict(rows[5],kind='gpu-presented',view=1))
        for i,r in enumerate(rows):r['sequence']=i+1
        result=summarize(rows)
        self.assertFalse(result['incomplete']);self.assertEqual(len(result['frames']),1)
        self.assertEqual(result['frames'][0]['prepare_ns'],5)
        rows[3]['operation']=8
        with self.assertRaises(ValueError):summarize(rows)
    def test_no_redraw_is_not_a_zero_latency_presentation(self):
        rows=self.rows();rows=[rows[0],rows[1],rows[-1]]
        for i,r in enumerate(rows):r['sequence']=i+1;r['detail']=0
        result=summarize(rows);self.assertEqual(result['unpresented'],1);self.assertFalse(result['frames'])
    def test_gpu_ack_names_frame_despite_older_retirement_after_routing(self):
        rows=self.rows();rows[3]['kind']='gpu-capture-start';rows[4]['kind']='gpu-presented'
        rows[-1]['view']=7
        rows.insert(3,dict(sequence=0,kind='gpu-presented',guest_ns=132,operation=6,detail=0,view=0))
        for i,r in enumerate(rows):r['sequence']=i+1
        result=summarize(rows)
        self.assertFalse(result['incomplete']);self.assertEqual(result['frames'][0]['frame'],7)
        rows[-1]['view']=8
        with self.assertRaisesRegex(ValueError,'missing acknowledged'):summarize(rows)
    def test_missing_records_never_produce_accepted_samples(self):
        for rows in [self.rows()[:-1],self.rows()[1:],self.rows()[:2]+self.rows()[3:]]:
            result=summarize(rows);self.assertTrue(result['incomplete']);self.assertFalse(result['frames'])
        rows=self.rows();rows[2]['guest_ns']=99
        self.assertTrue(summarize(rows)['incomplete'])
    def test_multiple_presentations_rejected(self):
        rows=self.rows();rows.insert(5,dict(rows[4]))
        for i,r in enumerate(rows):r['sequence']=i+1
        with self.assertRaises(ValueError):summarize(rows)
    def test_producer_only_frame_is_not_attributed_to_unchanged_input(self):
        rows=[r for r in self.rows() if r['kind']!='input-rendered']
        rows[1]['detail']=0;rows[-1]['detail']=0
        ack=dict(sequence=0,kind='content-presented',guest_ns=155,operation=99,detail=0,view=1)
        rows.insert(-1,ack)
        for i,r in enumerate(rows):r['sequence']=i+1
        result=summarize(rows)
        self.assertFalse(result['frames']);self.assertFalse(result['incomplete'])
        self.assertEqual(result['producer_only_presentations'],1)
        self.assertEqual(result['unpresented'],1)
        for mutation in ('missing-ack','early-ack','mismatched-frame','redraw-disagreement'):
            bad=[dict(r) for r in rows]
            if mutation=='missing-ack':bad[-2]['kind']='task-running'
            elif mutation=='early-ack':bad[-2]['guest_ns']=140
            elif mutation=='mismatched-frame':bad[2]['operation']=8
            else:bad[1]['detail']=1
            try:
                invalid=summarize(bad)
            except ValueError:continue
            self.assertTrue(invalid['incomplete']);self.assertFalse(invalid['frames'])
    def test_previous_frame_completion_is_not_new_input_latency(self):
        rows=self.rows()
        rows.insert(1,dict(sequence=0,kind='scanout-begun',guest_ns=105,operation=6,detail=99,view=0))
        for i,r in enumerate(rows):r['sequence']=i+1
        result=summarize(rows)
        self.assertFalse(result['incomplete'])
        self.assertEqual(len(result['frames']),1)
        self.assertEqual(result['frames'][0]['frame'],7)
        self.assertEqual(result['frames'][0]['route_ns'],10)
        self.assertEqual(result['frames'][0]['poll_to_observed_scanout_ns'],50)
        # A stale completion after routing is still ambiguous and rejected.
        rows[1],rows[2]=rows[2],rows[1]
        rows[1]['guest_ns']=104
        for i,r in enumerate(rows):r['sequence']=i+1
        with self.assertRaises(ValueError):summarize(rows)
    def test_earlier_publication_does_not_contaminate_producer_only_frame(self):
        rows=[r for r in self.rows() if r['kind']!='input-rendered']
        rows[1]['detail']=0;rows[-1]['detail']=0
        rows.insert(1,dict(sequence=0,kind='content-presented',guest_ns=105,operation=98,detail=0,view=1))
        rows.insert(-1,dict(sequence=0,kind='content-presented',guest_ns=155,operation=99,detail=0,view=1))
        for i,r in enumerate(rows):r['sequence']=i+1
        result=summarize(rows)
        self.assertFalse(result['incomplete']);self.assertFalse(result['frames'])
        self.assertEqual(result['producer_only_presentations'],1)
    def test_receipts_wait_for_both_outputs_and_allow_secondary_only(self):
        rows=self.rows();rows[3]['kind']='gpu-capture-start';rows[4]['kind']='gpu-presented'
        rows[3]['view']=1;rows[4]['view']=1
        def marker(kind,view,detail):return dict(sequence=0,kind=kind,guest_ns=160,operation=100,detail=detail,view=view)
        rows[-1:-1]=[marker('input-output-count',0,1),marker('input-output',1,7)]
        for i,r in enumerate(rows):r['sequence']=i+1
        self.assertEqual(summarize(rows)['frames'][0]['outputs'],[dict(output=1,frame=7)])
        dual=[dict(r) for r in rows]
        dual[5]['detail']=2
        dual.insert(4,dict(dual[3],view=0,operation=2,guest_ns=140))
        dual.insert(6,dict(dual[5],view=0,operation=2,guest_ns=155))
        dual.insert(-1,marker('input-output',0,2))
        for i,r in enumerate(dual):r['sequence']=i+1
        result=summarize(dual)
        self.assertFalse(result['incomplete']);self.assertEqual(result['frames'][0]['poll_to_observed_scanout_ns'],55)
        for bad_kind in ['missing-peer','duplicate-output','wrong-frame','early-ack']:
            bad=[dict(r) for r in dual]
            if bad_kind=='missing-peer':bad=[r for r in bad if not (r['kind']=='gpu-presented' and r['view']==0)]
            elif bad_kind=='duplicate-output':bad[-2]['view']=1
            elif bad_kind=='wrong-frame':bad[-2]['detail']=3
            else:bad[-2]['guest_ns']=145
            for i,r in enumerate(bad):r['sequence']=i+1
            if bad_kind=='early-ack':self.assertTrue(summarize(bad)['incomplete'])
            else:
                with self.assertRaises(ValueError):summarize(bad)

if __name__=='__main__':unittest.main()
