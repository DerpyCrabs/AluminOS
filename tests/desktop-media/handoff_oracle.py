#!/usr/bin/env python3
"""Real app close/reopen + PCM ownership gate, separate from video acceptance."""
import argparse,array,importlib.util,json,re,statistics,sys,wave
from pathlib import Path
sys.dont_write_bytecode=True
ROOT=Path(__file__).resolve().parents[2]
def load(name,path):
 spec=importlib.util.spec_from_file_location(name,path);module=importlib.util.module_from_spec(spec);spec.loader.exec_module(module);return module
ppm=load('handoff_ppm',ROOT/'scripts/test-display.py')
shell=load('handoff_shell',ROOT/'scripts/shell_oracle.py')

def identity(serial):
 begins=list(re.finditer(r'AUDIO-CONSUMER begin worker=(\d+) rate=(\d+) channels=(\d+)',serial))
 ends=list(re.finditer(r'AUDIO-CONSUMER end frames=(\d+) completed=(\d+) nonzero=(\d+)',serial))
 if (len(begins)!=2 or len(ends)!=2 or serial.count('AUDIO-CONSUMER begin ')!=2 or serial.count('AUDIO-CONSUMER end ')!=2):raise ValueError('two complete native streams required')
 workers=[int(b[1]) for b in begins]
 if min(workers)<=0 or workers[0]==workers[1] or any((b[2],b[3])!=('48000','2') for b in begins):raise ValueError('fresh positive callback worker and stereo48k required')
 counters=[tuple(map(int,e.groups())) for e in ends];old,new=counters
 if not (0<old[0]<192000 and 0<old[2]<383360 and old[2]<=2*old[0]):raise ValueError('old stream must close during actual playback')
 if not (192000<=new[0]<=193440 and new[2]==383360):raise ValueError('reopened stream did not play the full source')
 if any(f!=c or f%480 for f,c,n in counters):raise ValueError('device retirement incomplete')
 if not begins[0].start()<ends[0].start()<begins[1].start()<ends[1].start():raise ValueError('native stream ordering differs')
 launches=list(re.finditer(r'derp-native launch view=(\d+) status=0 producer=1 app=(\d+) reopen=(false|true)',serial))
 prior=[m for m in launches if m.start()<begins[0].start() and m[3]=='false']
 if len(prior)!=2:raise ValueError('root and independent audio app required')
 root,opened=prior;old_view,app=map(int,(opened[1],opened[2]))
 reopened=[m for m in launches if m[3]=='true']
 if len(reopened)!=1:raise ValueError('exactly one actual reopen required')
 reopened=reopened[0];new_view,new_app=map(int,(reopened[1],reopened[2]))
 if app<=0 or new_app!=app or new_view<=old_view or int(root[1])>=old_view:raise ValueError('same AppWindowId and fresh ViewId required')
 def marker(pattern):
  matches=list(re.finditer(pattern,serial))
  if len(matches)!=1:raise ValueError('missing/duplicate lifecycle marker: '+pattern)
  return matches[0].start()
 ready_old=marker(rf'\bderp-native ready view={old_view}(?=\s|$)')
 cancel=marker(rf'Shell retirement cancel view={old_view} requests=\d+ controllers=\d+')
 collected=marker(rf'Shell retirement collected view={old_view}(?=\s|$)')
 barrier=marker(rf'Shell retirement barrier view={old_view}(?=\s|$)')
 closed=marker(rf'derp-native closed view={old_view} result=Ok\(\(\)\)')
 close_audio=marker(rf'AUDIO-CONSUMER close worker={workers[0]} frames={old[0]} completed={old[1]}(?=\s|$)')
 discard=marker(rf'AUDIO-CONSUMER discard worker={workers[0]} pending=[01] frames={old[0]}')
 ready_new=marker(rf'\bderp-native ready view={new_view}(?=\s|$)')
 if not (opened.start()<ready_old<begins[0].start()<cancel<collected<barrier<closed<reopened.start()<ready_new<begins[1].start()):raise ValueError('view cancellation/collection/FIFO/close/reopen ordering differs')
 if not (begins[0].start()<discard<ends[0].start()<close_audio<begins[1].start()):raise ValueError('old device worker was not retired before handoff')
 return {'app':app,'old_view':old_view,'new_view':new_view,'root_view':int(root[1]),'old_worker':workers[0],'new_worker':workers[1],'old_nonzero':old[2]}

def waveform(path,old_nonzero):
 with wave.open(str(path),'rb') as sound:
  if (sound.getnchannels(),sound.getsampwidth(),sound.getframerate())!=(2,2,44100):raise ValueError('stereoS16@44100 required')
  data=array.array('h',sound.readframes(sound.getnframes()))
 if sys.byteorder!='little':data.byteswap()
 left,right=data[::2],data[1::2];audible=[(a,b) for a,b in zip(left,right) if abs(a)>1500]
 # Whole reopened four-second source plus the old source prefix; allow2% for
 # resampling and one discarded device period, rather than accepting a probe.
 expected=155680*(1+old_nonzero/383360)
 if not expected*.98<=len(audible)<=expected*1.02:raise ValueError('partial-old plus complete-new audible extent missing/extra')
 error=max(abs(a+b) for a,b in audible)
 if error>=8:raise ValueError('source stereo identity differs')
 crosses=[i for i in range(1,len(left)) if (left[i]<0)!=(left[i-1]<0) and max(abs(left[i]),abs(left[i-1]))>10]
 periods=[b-a for a,b in zip(crosses,crosses[1:]) if b-a<100]
 if len(periods)<3450 or not 49<=statistics.median(periods)<=51:raise ValueError('wrong media frequency')
 return {'frames':len(left),'audible_frames':len(audible),'stereo_error':error,'half_period':statistics.median(periods)}

def ended_player(frame):
 width,height,pixels=frame
 def at(x,y):return pixels[(y*width+x)*3:(y*width+x)*3+3]
 def light(value):return min(value)>170 and max(value)-min(value)<20
 return ((width,height)==(1024,768) and max(at(209,410))<80 and light(at(199,410))
         and all(light(at(x,371)) for x in (245,300,350,400,430)))

def verify(serial,requests,wav,restored,final):
 result=identity(serial)
 for url in ('/api/audio/metadata/arm-tone.wav','/api/media/arm-tone.wav'):
  if requests.count('DERP GET '+url+' status=200')<2:raise ValueError('both actual host media consumers required')
 if 'DERP POST /api/desktop/resolve status=200' not in requests:raise ValueError('real metadata resolve required')
 if 'Failed to create playback stream:' in serial or 'TEST FAIL' in serial:raise ValueError('guest media failure')
 restored,final=ppm.parse(restored.read_bytes()),ppm.parse(final.read_bytes())
 if not shell.match_body(*restored,serial,view=result['root_view']) or not shell.match_overlay(*restored,serial):raise ValueError('fresh restored root scanout differs from retained browser pixels')
 if not shell.match_body(*final,serial,view=result['new_view']) or not shell.match_overlay(*final,serial) or not ended_player(final):raise ValueError('fresh reopened ended player scanout required')
 result.update(waveform(wav,result['old_nonzero']));return result

if __name__=='__main__':
 p=argparse.ArgumentParser(description=__doc__)
 for name in ('serial','requests','wav','restored','final'):p.add_argument(name,type=Path)
 a=p.parse_args();print(json.dumps(verify(a.serial.read_text(),a.requests.read_text(),a.wav,a.restored,a.final),indent=2))
