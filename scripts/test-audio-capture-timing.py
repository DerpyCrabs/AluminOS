import os
from pathlib import Path
import struct
import subprocess
import tempfile
import unittest
import audio_capture_timing as timing

class Timing(unittest.TestCase):
    def test_delivery_pause_is_visible_with_identical_frame_coverage(self):
        def writes(delay):
            return [dict(first_frame=i*480,frames=480,begin_ns=i*10_000_000+(delay if i>=2 else 0),
                         end_ns=i*10_000_000+(delay if i>=2 else 0)) for i in range(5)]
        steady=timing.clip_timing(writes(0),0,2400)
        paused=timing.clip_timing(writes(200_000_000),0,2400)
        self.assertEqual(steady['required_initial_prebuffer_ns'],0)
        self.assertEqual(paused['required_initial_prebuffer_ns'],200_000_000)
        self.assertEqual(paused['max_interwrite_ns'],210_000_000)
        self.assertEqual(steady['frames'],paused['frames'])
        # Delayed fwrite completion counts even if call entry was on time.
        blocked=writes(0);blocked[-1]['end_ns']+=50_000_000
        self.assertEqual(timing.clip_timing(blocked,0,2400)['required_initial_prebuffer_ns'],50_000_000)

    def test_clip_boundaries_exclude_between_lease_silence(self):
        pcm=[dict(first_frame=0,frames=960,begin_ns=0,end_ns=0),
             dict(first_frame=960,frames=960,begin_ns=20_000_000,end_ns=20_000_000),
             dict(first_frame=1920,frames=960,begin_ns=2_000_000_000,end_ns=2_000_000_000)]
        self.assertEqual(timing.clip_timing(pcm,480,960)['required_initial_prebuffer_ns'],10_000_000)
        self.assertEqual(timing.clip_timing(pcm,1920,960)['required_initial_prebuffer_ns'],0)
        self.assertEqual(timing.clip_timing(pcm,100,200)['writes'],1)
        for start,count in [(-1,1),(0,0),(0,2881),(2880,1)]:
            with self.assertRaises(ValueError):timing.clip_timing(pcm,start,count)
        with self.assertRaises(ValueError):timing.clip_timing([pcm[0],pcm[2]],0,2880)

    def test_real_interposer_preserves_output_and_tracks_header_updates(self):
        with tempfile.TemporaryDirectory() as temp:
            directory=Path(temp);source=directory/'writer.c';binary=directory/'writer'
            source.write_text('''#include <stdio.h>
#include <assert.h>
int main(void){char b[1920]={0};b[0]=17;
FILE *f=fopen("usb-audio.wav","wb");assert(f);
assert(fwrite(b,44,1,f)==1);assert(fwrite(b,1920,1,f)==1);
assert(!fseek(f,4,SEEK_SET));assert(fwrite(b,4,1,f)==1);assert(!fclose(f));
FILE *other=fopen("unrelated","wb");assert(other);assert(fwrite(b,1920,1,other)==1);assert(!fclose(other));}
''')
            subprocess.run(['cc','-fno-builtin-fwrite',str(source),'-o',str(binary)],check=True)
            environment=timing.environment(directory,os.environ)
            subprocess.run([str(binary)],cwd=directory,env=environment,check=True)
            self.assertEqual((directory/'usb-audio.wav').stat().st_size,1964)
            self.assertEqual((directory/'usb-audio.wav').read_bytes()[44:],(directory/'unrelated').read_bytes())
            records=timing.read_records(directory/'usb-audio-writes.bin')
            self.assertEqual([(r[2],r[3]) for r in records],[(0,44),(44,1920),(4,4)])
            result=timing.verify(directory,480);self.assertEqual(result['writes'],1);self.assertFalse(result['continuity_verified'])
            with self.assertRaisesRegex(ValueError,'cover'):timing.verify(directory,479)
    def test_missing_bytes_and_invalid_time_fail_closed(self):
        with tempfile.TemporaryDirectory() as temp:
            directory=Path(temp);path=directory/'usb-audio-writes.bin'
            for records in [[(2,1,44,1920)],[(1,2,44,960),(1,3,1004,960)],[(1,2,48,1920)],[(1,2,44,1919)]]:
                path.write_bytes(b'AWTRACE1'+b''.join(struct.pack('=QQQQ',*r) for r in records))
                with self.assertRaises(ValueError):timing.verify(directory,480)
            for raw in [b'',b'AWTRACE1'+b'\0'*31]:
                path.write_bytes(raw)
                with self.assertRaisesRegex(ValueError,'malformed'):timing.read_records(path)
if __name__=='__main__':unittest.main()
