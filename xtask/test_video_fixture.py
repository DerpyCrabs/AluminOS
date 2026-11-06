#!/usr/bin/env python3
"""Exact MP4 identity, explicit mode isolation and actual TLS/range controls."""
import hashlib,http.client,importlib.util,json,os,socket,ssl,subprocess,sys,time
from pathlib import Path
sys.dont_write_bytecode=True
root=Path(__file__).resolve().parent.parent
script=Path(os.environ.get('ALUMINOS_VIDEO_FIXTURE_SCRIPT',root/'xtask/https_fixture.py'))
spec=importlib.util.spec_from_file_location('video_fixture',script);fixture=importlib.util.module_from_spec(spec);spec.loader.exec_module(fixture)
output=root/'target/video-https-fixture-tests'/str(time.time_ns());output.mkdir(parents=True)
media=(root/'xtask/fixtures/native-motion.mp4').read_bytes()
catalog=json.loads((root/'xtask/fixtures/native-motion.json').read_text())
assert catalog['bytes']==len(media) and catalog['sha256']==hashlib.sha256(media).hexdigest()
assert catalog['generator_sha256']==hashlib.sha256((root/catalog['generator']).read_bytes()).hexdigest()
assert hashlib.sha256(media).hexdigest()=='0e5a356f5733e44c174f48dd2cf3ef0480dd005058cdfae569841e2fdf5518b9'
assert b'avc1' in media and b'mp4a' in media and media[4:8]==b'ftyp'
silent=(root/'xtask/fixtures/native-video-only.mp4').read_bytes()
assert hashlib.sha256(silent).hexdigest()=='0513a9c1217af5c0b32d448a865e22fb4fa1336bf4bf46f1da37e282158cd377'
silent_catalog=json.loads((root/'xtask/fixtures/native-video-only.json').read_text())
assert silent_catalog['bytes']==len(silent) and silent_catalog['sha256']==hashlib.sha256(silent).hexdigest()
assert silent_catalog['source_sha256']==hashlib.sha256(media).hexdigest()
assert b'avc1' in silent and b'mp4a' not in silent
gpu=(root/'xtask/fixtures/native-video-av720p60.mp4').read_bytes()
gpu_catalog=json.loads((root/'xtask/fixtures/native-video-av720p60.json').read_text())
assert gpu_catalog['bytes']==len(gpu) and gpu_catalog['sha256']==hashlib.sha256(gpu).hexdigest()
assert (gpu_catalog['width'],gpu_catalog['height'],gpu_catalog['fps'],gpu_catalog['frames'])==(1280,720,60,240)
assert b'avc1' in gpu and b'mp4a' in gpu
assert gpu_catalog['audio']['decoded_frames'] >= 48000 * 4
for mode,private in [('serve_audio',False),('serve_video',False),('serve_browser',False),('serve_browser',True)]:
    directory=output/(mode+('-private' if private else ''));fixture.prepare(directory)
    (directory/'native-motion.mp4').write_bytes(media)
    env=os.environ.copy();env.pop('ALUMINOS_DERP_ORIGIN',None)
    env.pop('ALUMINOS_PRIVATE_OBSERVATION_VIDEO',None)
    if private:env['ALUMINOS_PRIVATE_OBSERVATION_VIDEO']=str(root/'xtask/fixtures/native-motion.mp4')
    stability_path=os.environ.get('ALUMINOS_TEST_STABILITY_MANIFEST')
    if stability_path:env['ALUMINOS_VIDEO_STABILITY_MANIFEST']=stability_path
    else:env.pop('ALUMINOS_VIDEO_STABILITY_MANIFEST',None)
    with (directory/'requests.log').open('wb') as log,(directory/'server.stderr.log').open('wb') as errors:
        child=subprocess.Popen([sys.executable,str(script),mode,str(directory)],stdout=log,stderr=errors,env=env)
        try:
            deadline=time.monotonic()+5
            while not (directory/'ready').exists():
                assert child.poll() is None and time.monotonic()<deadline
                time.sleep(.01)
            trust=ssl.create_default_context(cafile=str(directory/'ca.pem'))
            def get(path,range_header=None):
                with socket.create_connection(('127.0.0.1',8443 if mode=='serve_browser' else 18443),timeout=3) as raw:
                    with trust.wrap_socket(raw,server_hostname='aluminos.test') as tls:
                        headers=f'Range: {range_header}\r\n' if range_header else ''
                        tls.sendall(f'GET {path} HTTP/1.1\r\nHost: aluminos.test\r\n{headers}Connection: close\r\n\r\n'.encode())
                        response=http.client.HTTPResponse(tls);response.begin()
                        return response.status,dict(response.getheaders()),response.read()
            if mode=='serve_browser':
                status,headers,page=get('/browser-video')
                assert status==200 and b'/browser-video.mp4' in page and b'<video' in page
                assert b'autoplay' not in page and b'setInterval' not in page
                assert get('/browser-video.mp4')[2]==(media if private else gpu)
                if private:
                    status,_,part=get('/browser-video.mp4','bytes=7-63')
                    assert status==206 and part==media[7:64]
                status,_,page=get('/browser-audio-observation')
                assert status==200 and (b' loop' in page)==(not private) and b'aluminos.audio-observe.' in page
                if stability_path:
                    from video_stability import load
                    _,long_video=load(stability_path)
                    assert get('/browser-video-stability')[0]==200
                    assert b' loop' not in get('/browser-video-stability')[2]
                    status,_,part=get('/browser-video-stability.mp4','bytes=7-63')
                    assert status==206 and part==long_video[7:64]
                    assert get('/browser-video-stability.mp4')[2]==long_video
                else:assert get('/browser-video-stability.mp4')[0]==404
                status,headers,body=get('/browser-video.mp4','bytes=7-63')
                expected=media if private else gpu
                assert status==206 and body==expected[7:64]
                assert get('/browser-video.mp4',f'bytes={len(expected)}-')[0]==416
                continue
            assert get('/browser-video')[0]==404
            assert get('/browser-video.mp4')[0]==404
            status,headers,page=get('/native-audio')
            assert status==200
            if mode=='serve_audio':
                assert b'<audio id="media"' in page and b'/native-motion.mp4' not in page
                assert get('/native-motion.mp4')[0]==404
            else:
                assert b'<video id="media"' in page and b'/native-motion.mp4' in page
                assert b'setInterval' not in page and b'autoplay' not in page
                status,headers,body=get('/native-motion.mp4')
                assert status==200 and headers['Content-Type']=='video/mp4' and body==media
                status,headers,body=get('/native-motion.mp4','bytes=7-63')
                assert status==206 and body==media[7:64] and headers['Content-Range']==f'bytes 7-63/{len(media)}'
                assert get('/native-motion.mp4',f'bytes={len(media)}-')[0]==416
        finally:
            child.terminate();child.wait(timeout=5)
invalid=output/'invalid';fixture.prepare(invalid);(invalid/'native-motion.mp4').write_bytes(media[:-1])
with (invalid/'stderr.log').open('wb') as errors:
    result=subprocess.run([sys.executable,str(script),'serve_video',str(invalid)],stdout=subprocess.DEVNULL,stderr=errors,timeout=5)
assert result.returncode!=0 and not (invalid/'ready').exists()
print('PASS: pinned H264/AAC and silent H264, browser mode isolation, real TLS/ranges and changed-input rejection')
