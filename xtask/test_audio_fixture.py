#!/usr/bin/env python3
"""Real TLS/range controls for the exact deterministic audio inputs, no guest."""
import hashlib,http.client,importlib.util,io,os,socket,ssl,subprocess,sys,time,wave
from pathlib import Path
sys.dont_write_bytecode=True
root=Path(__file__).resolve().parent.parent
script=Path(os.environ.get('ALUMINOS_AUDIO_FIXTURE_SCRIPT',root/'xtask/https_fixture.py'))
spec=importlib.util.spec_from_file_location('audio_fixture',script);fixture=importlib.util.module_from_spec(spec);spec.loader.exec_module(fixture)
output=root/'target/audio-https-fixture-tests'/str(time.time_ns());output.mkdir(parents=True)
flac=(root/'xtask/fixtures/native-tone.flac').read_bytes()
assert hashlib.sha256(flac).hexdigest()=='51104a15781dfb224d11c34f1d0c1466c7292ebdd5540212b56637bd417ef1e6'
assert flac[:4]==b'fLaC' and flac[4]&127==0 and int.from_bytes(flac[5:8],'big')==34
stream=int.from_bytes(flac[18:26],'big')
assert (stream>>44,((stream>>41)&7)+1,((stream>>36)&31)+1,stream&((1<<36)-1))==(48000,2,16,24000)
with wave.open(io.BytesIO(fixture.native_audio_tone()),'rb') as sound:pcm=sound.readframes(sound.getnframes())
assert flac[26:42]==hashlib.md5(pcm,usedforsecurity=False).digest()
for codec in ('wav','flac'):
    directory=output/codec;fixture.prepare(directory)
    (directory/'audio-codec').write_text(codec+'\n');(directory/'native-tone.flac').write_bytes(flac)
    env=os.environ.copy();env.pop('ALUMINOS_DERP_ORIGIN',None)
    with (directory/'requests.log').open('wb') as log,(directory/'server.stderr.log').open('wb') as errors:
        child=subprocess.Popen([sys.executable,str(script),'serve_audio',str(directory)],stdout=log,stderr=errors,env=env)
        try:
            deadline=time.monotonic()+5
            while not (directory/'ready').exists():
                assert child.poll() is None
                assert time.monotonic()<deadline
                time.sleep(.01)
            trust=ssl.create_default_context(cafile=str(directory/'ca.pem'))
            def get(path,range_header=None):
                with socket.create_connection(('127.0.0.1',18443),timeout=3) as raw:
                    with trust.wrap_socket(raw,server_hostname='aluminos.test') as tls:
                        headers=f'Range: {range_header}\r\n' if range_header else ''
                        tls.sendall(f'GET {path} HTTP/1.1\r\nHost: aluminos.test\r\n{headers}Connection: close\r\n\r\n'.encode())
                        response=http.client.HTTPResponse(tls);response.begin()
                        return response.status,dict(response.getheaders()),response.read()
            status,headers,page=get('/native-audio')
            assert status==200 and f'/native-tone.{codec}'.encode() in page
            payload=flac if codec=='flac' else fixture.native_audio_tone()
            status,headers,body=get(f'/native-tone.{codec}')
            assert status==200 and headers['Content-Type']==f'audio/{codec}' and body==payload
            (directory/f'served.{codec}').write_bytes(body)
            status,headers,body=get(f'/native-tone.{codec}','bytes=7-63')
            assert status==206 and body==payload[7:64] and headers['Content-Range']==f'bytes 7-63/{len(payload)}'
            assert get(f'/native-tone.{codec}',f'bytes={len(payload)}-')[0]==416
        finally:
            child.terminate();child.wait(timeout=5)
print('PASS: exact WAV/FLAC source identity, decoded-source MD5, real authenticated TLS and valid/invalid byte ranges')
