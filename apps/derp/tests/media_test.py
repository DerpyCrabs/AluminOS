#!/usr/bin/env python3
import importlib.util,io,struct,tempfile,unittest,wave,zlib
from pathlib import Path
root=Path(__file__).resolve().parents[3]
spec=importlib.util.spec_from_file_location('prepare_media',root/'apps/derp/prepare_media.py')
media=importlib.util.module_from_spec(spec);spec.loader.exec_module(media)
class Inputs(unittest.TestCase):
    def test_actual_wave_and_png_payloads(self):
        files=media.inputs()
        with wave.open(io.BytesIO(files['arm-tone.wav'])) as sound:
            self.assertEqual((sound.getnchannels(),sound.getsampwidth(),sound.getframerate(),sound.getnframes()),(2,2,48000,192000))
            samples=struct.unpack('<'+str(sound.getnframes()*2)+'h',sound.readframes(sound.getnframes()))
            self.assertTrue(any(samples));self.assertTrue(all(a==-b for a,b in zip(samples[::2],samples[1::2])))
        png=files['arm-colors.png'];self.assertEqual(png[:8],b'\x89PNG\r\n\x1a\n');offset=8;rows=b''
        while offset<len(png):
            length=struct.unpack('>I',png[offset:offset+4])[0];kind=png[offset+4:offset+8];data=png[offset+8:offset+8+length]
            self.assertEqual(struct.unpack('>I',png[offset+8+length:offset+12+length])[0],zlib.crc32(kind+data))
            if kind==b'IDAT':rows+=zlib.decompress(data)
            offset+=12+length
        self.assertEqual(len(rows),180*(320*3+1))
        for x,y,color in [(0,0,(220,40,60)),(319,0,(30,160,80)),(0,179,(30,100,230)),(319,179,(240,190,20))]:
            self.assertEqual(tuple(rows[y*961+1+x*3:y*961+4+x*3]),color)
    def test_preserves_differing_and_dangling_symlink_inputs(self):
        (root/'target').mkdir(exist_ok=True)
        directory=Path(tempfile.mkdtemp(prefix='derp-media-inputs-',dir=root/'target'))
        (directory/'arm-notes.txt').write_bytes(b'keep edited data')
        with self.assertRaises(ValueError):media.provision(directory)
        self.assertEqual((directory/'arm-notes.txt').read_bytes(),b'keep edited data');self.assertFalse((directory/'arm-tone.wav').exists())
        (directory/'arm-notes.txt').unlink();outside=directory/'missing-owner-file'
        (directory/'arm-tone.wav').symlink_to(outside)
        with self.assertRaises(ValueError):media.provision(directory)
        self.assertFalse(outside.exists());self.assertFalse((directory/'arm-notes.txt').exists())
        with self.assertRaises(ValueError):media.provision(root/'apps/derp/fixtures-unauthorized')
if __name__=='__main__':unittest.main()
