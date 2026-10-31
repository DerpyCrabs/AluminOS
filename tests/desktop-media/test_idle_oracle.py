#!/usr/bin/env python3
"""Host-measurement accounting/contamination controls; no performance claims."""
import copy,sys,unittest
sys.dont_write_bytecode=True
from idle_oracle import parse_stat,cpu_delta,bind_samples,live_views,quiet_interval,metrics,tcp_owned,network,phases

def stat(pid=41,user=100,system=20,start=7,guest=80,comm='CPU ) 0/KVM'):
 fields=['0']*44;fields[0]='S';fields[11]=str(user);fields[12]=str(system);fields[17]='3';fields[19]=str(start);fields[21]='123';fields[40]=str(guest)
 return f'{pid} ({comm}) '+' '.join(fields)
def sample(ns,user,system):
 # Guest time must actually advance to catch double-counting regressions.
 process=stat(user=user,system=system,guest=user-20);vcpu=stat(pid=42,user=user-10,system=system-2,guest=user-30)
 return {'monotonic_ns':ns,'read_span_ns':50,'process':parse_stat(process),'vcpu':parse_stat(vcpu),'raw_process_stat':process,'raw_vcpu_stat':vcpu}
class Controls(unittest.TestCase):
 def test_stat_spaces_parentheses_and_guest_is_already_in_user(self):
  a=parse_stat(stat());self.assertEqual((a['pid'],a['user_ticks'],a['system_ticks'],a['start_ticks'],a['guest_ticks']),(41,100,20,7,80))
  result=cpu_delta([sample(1_000_000_000,100,20),sample(3_000_000_000,180,40)],100)
  self.assertEqual(result['process_cpu_seconds'],1);self.assertEqual(result['process_cpu_percent'],50)
  self.assertEqual(result['vcpu_cpu_seconds'],1)
  for wrong in ['41 no-parentheses',stat().rsplit(' ',40)[0],stat(user=-1),stat(pid=0)]:
   with self.assertRaises(ValueError):parse_stat(wrong)
 def test_reuse_clock_and_counter_regressions_are_rejected(self):
  rows=[sample(1_000_000_000,100,20),sample(2_000_000_000,130,30),sample(3_000_000_000,180,40)]
  for mutation in [lambda r:r[1]['process'].update(start_ticks=8),lambda r:r[1]['vcpu'].update(pid=43),lambda r:r[1].update(monotonic_ns=0),lambda r:r[1]['process'].update(user_ticks=1),lambda r:r[1]['vcpu'].update(state='T')]:
   wrong=copy.deepcopy(rows);mutation(wrong)
   with self.assertRaises(ValueError):cpu_delta(wrong,100)
  with self.assertRaises(ValueError):cpu_delta(rows,0)
 def test_raw_stats_and_qmp_bind_samples_to_the_owned_vm_thread(self):
  rows=[sample(1_000_000_000,100,20),sample(2_000_000_000,130,30)]
  host={'qemu_pid':41,'vcpu_tid':42}
  packets=[{'host-command':{'execute':'query-cpus-fast','id':'cpu'}},{'id':'cpu','return':[{'cpu-index':0,'thread-id':42}]}]
  bind_samples(rows,host,packets)
  for mutate in [lambda r,h,p:r[0]['vcpu'].update(user_ticks=0),lambda r,h,p:h.update(vcpu_tid=43),lambda r,h,p:h.update(qemu_pid=45),lambda r,h,p:p[-1]['return'].append({'cpu-index':1,'thread-id':43}),lambda r,h,p:p.clear(),lambda r,h,p:r[0].pop('raw_vcpu_stat')]:
   wrong,h,q=copy.deepcopy(rows),copy.deepcopy(host),copy.deepcopy(packets);mutate(wrong,h,q)
   with self.assertRaises(ValueError):bind_samples(wrong,h,q)
 def test_only_actual_live_ready_apps_count(self):
  serial='derp-native launch view=3 status=0 producer=1 app=2 reopen=false\nderp-native ready view=3\nderp-native launch view=4 status=0 producer=1 app=3 reopen=false\n'
  self.assertEqual(live_views(serial),{3:True,4:False})
  serial+='derp-native ready view=4\n';self.assertEqual(live_views(serial),{3:True,4:True})
  self.assertEqual(live_views(serial+'derp-native closed view=4 result=Ok(())\n'),{3:True})
  with self.assertRaises(ValueError):live_views(serial+'derp-native launch view=4 status=0 producer=1 app=4 reopen=false\n')
 def test_no_monitor_commands_or_pause_inside_measurement(self):
  packets=[{'host_ns':1,'host-command':{'execute':'screendump'}},{'host_ns':12,'host-command':{'execute':'query-status'}}]
  quiet_interval(packets,2,10)
  for name in ['screendump','stop','cont','input-send-event','query-status']:
   with self.assertRaises(ValueError):quiet_interval(packets+[{'host_ns':5,'host-command':{'execute':name}}],2,10)
  with self.assertRaises(ValueError):quiet_interval([{'event':'STOP'}],2,10)
 def test_metric_absence_is_not_zero_and_sparse_counts_are_bounded(self):
  before='service-poll count=4096 network-total-ns=20 input-total-ns=30\nnative-presentation count=64 compose-total-ns=10 scanout-total-ns=20\n'
  during='service-poll count=8192 network-total-ns=40 input-total-ns=50\nsurface-composition damage-rectangles=1 scanout-copy-bytes=1024\n'
  result=metrics(before,during);self.assertEqual(result['service_poll_count_bounds'],[1,8191]);self.assertEqual(result['presentation_count_bounds'],[0,63]);self.assertEqual(result['composition_presentations'],1)
  self.assertIsNone(metrics('','')['service_poll_marker_delta']);self.assertFalse(result['exact_task_count_available'])
 def test_tcp_only_owned_fixture_sockets(self):
  row='0: 0100007F:CAFE 0100007F:480C 01 00000001:00000002 00:0 0 1000 0 55 1'
  found=tcp_owned(row,{55},18444);self.assertEqual(len(found),1);self.assertEqual((found[0]['tx_queue'],found[0]['rx_queue']),(1,2))
  self.assertEqual(tcp_owned(row,{56},18444),[]);self.assertEqual(tcp_owned(row,{55},18443),[])
 def fixture_phases(self):
  a='derp-native launch view=3 status=0 producer=1 app=2 reopen=false\nderp-native ready view=3\n'
  b=a+'derp-native launch view=4 status=0 producer=1 app=3 reopen=false\nderp-native ready view=4\n'
  serial=b+'derp-native closed view=4 result=Ok(())\n';rows=[]
  for index,(label,views,prefix) in enumerate([('A1',[3],a),('B',[3,4],b),('A2',[3],serial)]):
   samples=[sample((index*30+second+1)*1_000_000_000,100+index*1000+second*10,20+index*100+second) for second in range(21)]
   rows.append(dict(label=label,expected_views=views,serial_start=len(prefix),serial_end=len(prefix),requests_start=0,requests_end=0,complete=True,samples=samples,cpu=cpu_delta(samples,100),metrics=metrics(prefix,''),network=network('','')))
  return dict(qemu_exit=0,quit_acknowledged=True,phases=rows),serial
 def test_full_matched_phase_order_identity_and_raw_summary(self):
  result,serial=self.fixture_phases();self.assertEqual(len(phases(result,[],serial,'',100)),3)
  for mutation in [lambda r:r['phases'].pop(),lambda r:r['phases'].reverse(),lambda r:r['phases'][1].update(expected_views=[3]),lambda r:r['phases'][2]['samples'][0]['vcpu'].update(start_ticks=77),lambda r:r['phases'][1]['cpu'].update(vcpu_cpu_percent=0),lambda r:r.update(qemu_exit=1),lambda r:r['phases'][1].update(serial_end=len(serial)+1)]:
   wrong=copy.deepcopy(result);mutation(wrong)
   with self.assertRaises(ValueError):phases(wrong,[],serial,'',100)
 def test_phase_replay_rejects_intervention_and_live_window_mismatch(self):
  result,serial=self.fixture_phases()
  with self.assertRaises(ValueError):phases(result,[dict(host_ns=35_000_000_000,**{'host-command':{'execute':'screendump'}})],serial,'',100)
  with self.assertRaises(ValueError):phases(result,[],serial.replace('ready view=4','ready view=5'),'',100)
if __name__=='__main__':unittest.main()
