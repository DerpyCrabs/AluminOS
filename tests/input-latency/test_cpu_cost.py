import unittest
import cpu_cost as c


def stat(pid,ticks):
    fields=['0']*52
    for i,v in {0:'R',11:str(ticks),12:'0',17:'1',19:'123',21:'100',40:str(ticks//2)}.items():fields[i]=v
    return f'{pid} (CPU 0/KVM) '+ ' '.join(fields)


def fixture():
    reply={'id':'observe-cpus','return':[{'cpu-index':0,'thread-id':12}]}
    obs={'qemu_pid':11,'vcpu_tid':12,'qmp':reply}
    packets=[{'host-command':{'execute':'query-cpus-fast','id':'observe-cpus'}},reply]
    reports=[dict(accepted=True,kind='key' if i<200 else 'wheel',input_host_us=1_000_000+i*4000,flush_host_us=3_000_000) for i in range(400)]
    samples=[]
    for i in range(99,302):
        s=dict(real_start_ns=i*10_000_000,real_end_ns=i*10_000_000+1000,monotonic_ns=i*10_000_000+500,read_span_ns=1000)
        for kind,pid in [('process',11),('vcpu',12)]:
            s['raw_'+kind+'_stat']=stat(pid,i);s[kind]=c.parse_stat(s['raw_'+kind+'_stat'])
        samples.append(s)
    return samples,reports,obs,packets,100


class Cost(unittest.TestCase):
    def test_exact_workload_and_guest_ticks_not_double_counted(self):
        r=c.reduce(*fixture())
        self.assertEqual(r['accepted'],400)
        self.assertEqual(r['endpoint_outer_slack_ns'],[10_000_000,1000])
        self.assertAlmostEqual(r['costs']['vcpu']['mean_outer_percent'],100)
        self.assertLess(r['costs']['vcpu']['upper_percent'],103)

    def test_rejects_missing_bracket_or_excessive_slack(self):
        for cut in (lambda s:s[3:],lambda s:s[:-3],lambda s:[dict(s[0],real_start_ns=900_000_000,real_end_ns=900_001_000,monotonic_ns=900_000_500)]+s[8:]):
            args=list(fixture());args[0]=cut(args[0])
            with self.assertRaises(ValueError):c.reduce(*args)

    def test_rejects_wrong_raw_actual_identity(self):
        args=list(fixture());args[2]['vcpu_tid']=99
        with self.assertRaises(ValueError):c.reduce(*args)
        args=list(fixture());args[0][8]['raw_process_stat']=stat(99,107)
        with self.assertRaises(ValueError):c.reduce(*args)

    def test_requires_complete_unchanged_400_event_workload(self):
        for modify in (lambda r:r.pop(),lambda r:r[0].update(accepted=False),lambda r:r[200].update(kind='key')):
            args=list(fixture());modify(args[1])
            with self.assertRaises(ValueError):c.reduce(*args)

    def test_rejects_duplicate_query_reply_or_missing_identity(self):
        for which in ('query','reply','missing'):
            args=list(fixture())
            if which=='query':args[3].insert(0,args[3][0])
            elif which=='reply':args[3].append(args[3][-1])
            else:args[2]['qmp']['return'][0].pop('thread-id')
            with self.assertRaises(ValueError):c.reduce(*args)

    def test_rejects_clock_or_counter_regression(self):
        for key in ('real_start_ns','monotonic_ns'):
            args=list(fixture());args[0][10][key]=0
            with self.assertRaises(ValueError):c.reduce(*args)
        args=list(fixture());args[0][10]['process']['user_ticks']=0
        with self.assertRaises(ValueError):c.reduce(*args)

    def test_fixed_cost_threshold_includes_both_process_and_vcpu(self):
        def report(n):return {'costs':{kind:{'lower_percent':n,'upper_percent':n+1} for kind in ('process','vcpu')}}
        self.assertTrue(c.compare(report(20),report(31),report(22))['passed'])
        self.assertFalse(c.compare(report(20),report(32),report(22))['passed'])
        candidate=report(20);candidate['costs']['vcpu']['upper_percent']=33
        self.assertFalse(c.compare(report(20),candidate,report(22))['passed'])

    def test_live_workload_required_but_later_teardown_retained(self):
        args=list(fixture());last=args[0][-1]
        last['raw_process_stat']=last['raw_process_stat'].replace(') R ',') Z ')
        last['process']=c.parse_stat(last['raw_process_stat'])
        c.reduce(*args) # last3.01s sample is outside the live3.00s endpoint
        args=list(fixture());middle=args[0][20]
        middle['raw_process_stat']=middle['raw_process_stat'].replace(') R ',') Z ')
        middle['process']=c.parse_stat(middle['raw_process_stat'])
        with self.assertRaises(ValueError):c.reduce(*args)


if __name__=='__main__':unittest.main()
