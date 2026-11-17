"""Real PipeWire clock probe; intentionally separate from guest qualification."""
import json
from pathlib import Path
import struct
import subprocess
import sys
import time
import unittest
import copy
from unittest.mock import Mock


from usb_audio_sink import verify, LiveAudio


def main():
    binary=Path(sys.argv[1]).resolve();root=Path(__file__).resolve().parents[1]
    directory=root/'target/usb-audio-sink'/str(time.time_ns());directory.mkdir(parents=True)
    pcm=b''.join(struct.pack('<hh',v,-v) for v in ((n%97-48)*64 for n in range(48000)))
    results=[]
    for starved in (False,True):
        report=directory/('starved.json' if starved else 'continuous.json')
        with (directory/('starved.log' if starved else 'continuous.log')).open('w') as log:
            child=subprocess.Popen([str(binary),str(report)],stdin=subprocess.PIPE,stdout=log,stderr=log)
            try:
                if starved:
                    child.stdin.write(pcm[:38400]);child.stdin.flush();time.sleep(.7)
                    child.communicate(pcm[38400:],timeout=10)
                else:child.communicate(pcm,timeout=10)
                if child.returncode:raise RuntimeError(f'PipeWire probe failed: {report}')
                results.append(verify(json.loads(report.read_text()),starved))
            finally:
                if child.poll() is None:child.kill();child.wait()
    (directory/'summary.json').write_text(json.dumps(results,indent=2)+'\n')
    print(json.dumps({'artifacts':str(directory),'results':results}))


class ClockValidation(unittest.TestCase):
    def test_live_transport_is_bounded_and_does_not_hide_partial_writes(self):
        audio=LiveAudio.__new__(LiveAudio)
        sender=Mock();sender.send.return_value=8
        lease=dict(sender=sender,bytes=0)
        audio.current=lease;audio.leases=[lease]
        audio.feed(bytes(8));self.assertEqual(lease['bytes'],8)
        sender.send.return_value=4
        with self.assertRaises(RuntimeError):audio.feed(bytes(8))
        self.assertEqual(lease['bytes'],8)
        sender.send.side_effect=BlockingIOError
        with self.assertRaises(BlockingIOError):audio.feed(bytes(8))
        with self.assertRaises(RuntimeError):audio.reports()
        audio.end();audio.end();sender.close.assert_called_once()

    def report(self):
        return dict(failed=False,drained=True,received=192000,consumed=192000,shortages=0,
            events=[dict(ticks=i*480,now=1_000_000_000+i*10_000_000,num=1,denom=48000,requested=480,provided=480) for i in range(100)])

    def test_continuous_clock_and_negative_control(self):
        report=self.report();self.assertEqual(verify(report,False)['clock_discontinuities'],0)
        with self.assertRaises(ValueError):verify(report,True)
        report['shortages']=1
        self.assertEqual(verify(report,True)['shortages'],1)
        with self.assertRaises(ValueError):verify(report,False)

    def test_reject_missing_drain_incomplete_pcm_clock_gap_and_reversal(self):
        for mutation in range(7):
            report=copy.deepcopy(self.report())
            if mutation==0:report['drained']=False
            elif mutation==1:report['consumed']-=4
            elif mutation==2:report['events'][4]['ticks']+=1
            elif mutation==3:report['events'][4]['now']=0
            elif mutation==4:report['events'][4]['denom']=44100
            elif mutation==5:report['events']=[]
            else:report['failed']=True
            with self.subTest(mutation=mutation),self.assertRaises(ValueError):verify(report,False)


if __name__=='__main__':
    if sys.argv[1:]==['--unit']:unittest.main(argv=[sys.argv[0]])
    else:main()
