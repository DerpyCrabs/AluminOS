#!/usr/bin/env python3
"""Per-invocation authenticated TLS fixture; stdout is an exact evidence protocol."""
import base64
import gzip
import http.server
import hashlib
import json
import os
import re
from pathlib import Path
import secrets
import ssl
import subprocess
import sys
import time
import threading

DEFAULT_APP_SERVER = 'http://127.0.0.1:3001'


def app_server_origin(value):
    """Validate the real server reached through the host desktop-client gateway."""
    import ipaddress
    from urllib.parse import urlsplit
    if not isinstance(value, str) or not value or any(c.isspace() or ord(c) < 32 or ord(c) == 127 for c in value):
        raise ValueError('application server must be an HTTP(S) origin')
    url = urlsplit(value)
    try:
        hostname, port = url.hostname, url.port
        if (url.scheme not in ('http', 'https') or not hostname or
            url.username is not None or url.password is not None or
            url.path not in ('', '/') or '?' in value or '#' in value or
            (port is not None and not 1 <= port <= 65535)):
            raise ValueError('application server must be an HTTP(S) origin without credentials or a path')
        try:
            address = ipaddress.ip_address(hostname)
            host = f'[{address}]' if address.version == 6 else str(address)
        except ValueError:
            host = hostname.encode('idna').decode('ascii').lower()
            labels = host.removesuffix('.').split('.')
            if len(host) > 253 or any(not re.fullmatch(r'[a-zA-Z0-9](?:[a-zA-Z0-9-]{0,61}[a-zA-Z0-9])?', label) for label in labels):
                raise ValueError('invalid application server hostname')
        # urlsplit treats an empty explicit port as absent; reject that typo.
        if url.netloc.endswith(':'):
            raise ValueError('application server port is empty')
        return f'{url.scheme}://{host}' + (f':{port}' if port is not None else '')
    except (UnicodeError, ValueError) as error:
        raise ValueError('invalid application server origin') from error


def serve_desktop_client(directory, port=18444, shell_input=False):
    """Host gateway to an existing server; this does not run a guest-owned server."""
    origin = app_server_origin(os.environ.get('ALUMINOS_APP_SERVER', DEFAULT_APP_SERVER))
    serve(directory, handshake_timeout=None, port=port, app_server=origin, shell_input=shell_input)


def derp_origin(value):
    """A dedicated host-side backend for real app compatibility experiments.

    This is outside the guest and is not the native service bridge.
    """
    from urllib.parse import urlsplit
    url = urlsplit(value)
    if (url.scheme != 'http' or url.hostname != '127.0.0.1' or
        url.username is not None or url.password is not None or
        url.path not in ('', '/') or url.query or url.fragment or
        url.port is None or not 1 <= url.port <= 65535):
        raise ValueError('derp origin must be a dedicated loopback HTTP port')
    return url.port


def desktop_media_origin(value):
    if derp_origin(value)!=31983:
        raise ValueError('desktop media requires explicit loopback origin31983')
    return 'http://127.0.0.1:31983'

def serve_desktop_media(directory):
    desktop_media_origin(os.environ.get('ALUMINOS_DERP_ORIGIN',''))
    serve(directory,handshake_timeout=30,port=18444)


def prepare(directory):
    directory = Path(directory)
    directory.mkdir(mode=0o700)
    def openssl(*args):
        subprocess.run(['openssl', *args], cwd=directory, check=True,
                       stdout=subprocess.DEVNULL, stderr=subprocess.PIPE, timeout=20)
    openssl('ecparam', '-name', 'prime256v1', '-genkey', '-noout', '-out', 'ca.key')
    openssl('req', '-new', '-x509', '-sha256', '-key', 'ca.key', '-days', '2',
            '-subj', '/CN=AluminOS invocation CA', '-addext', 'basicConstraints=critical,CA:TRUE',
            '-addext', 'keyUsage=critical,keyCertSign,cRLSign', '-out', 'ca.pem')
    openssl('ecparam', '-name', 'prime256v1', '-genkey', '-noout', '-out', 'server.key')
    openssl('req', '-new', '-key', 'server.key', '-subj', '/CN=aluminos.test', '-out', 'server.csr')
    (directory / 'extensions').write_text('subjectAltName=DNS:aluminos.test,DNS:derpbird-pane.test\nbasicConstraints=critical,CA:FALSE\nkeyUsage=critical,digitalSignature\nextendedKeyUsage=serverAuth\n')
    openssl('x509', '-req', '-in', 'server.csr', '-CA', 'ca.pem', '-CAkey', 'ca.key',
            '-CAcreateserial', '-days', '1', '-sha256', '-extfile', 'extensions', '-out', 'server.pem')
    openssl('x509', '-in', 'ca.pem', '-outform', 'DER', '-out', 'https-root.der')
    (directory / 'https-nonce').write_text(secrets.token_hex(16))
    for name in ['ca.key', 'server.key']:
        (directory / name).chmod(0o600)



def native_audio_tone(frames=24000):
    import array, io, math, wave
    samples=array.array('h')
    for frame in range(frames):
        sample=round(8192*math.sin(2*math.pi*440*frame/48000))
        samples.extend((sample,-sample))
    if sys.byteorder!='little':samples.byteswap()
    output=io.BytesIO()
    with wave.open(output,'wb') as sound:
        sound.setnchannels(2);sound.setsampwidth(2);sound.setframerate(48000)
        sound.writeframes(samples.tobytes())
    return output.getvalue()


def usb_audio_fixture_enabled():
    return (os.environ.get('ALUMINOS_DIAGNOSTIC') in ('browser-audio','audio-controls','desktop-media') or os.environ.get('ALUMINOS_USB_AUDIO')=='1'
            or os.environ.get('ALUMINOS_USB_COMPOSITE') in ('audio-storage','audio-storage-pair'))


def usb_audio_script(nonce):
    if not re.fullmatch('[0-9a-f]{32}',nonce):raise ValueError('invalid USB audio nonce')
    return ("""<script>(()=>{let started=false;const nonce='"""+nonce+"""';
async function play(cycle){const audio=new Audio('/native-tone.wav');window.usbQualificationAudio=audio;
const report=ok=>fetch('/usb-audio-result?nonce='+nonce+'&cycle='+cycle+'&ok='+ok);
audio.onended=async()=>{audio.pause();await report(1);if(cycle===3)return;
const next=async()=>{try{const response=await fetch('/usb-audio-next?nonce='+nonce);
if(await response.text()===String(cycle+1)){play(cycle+1);return;}}catch(e){}setTimeout(next,50);};next();};
audio.onerror=()=>report(0);audio.play().catch(()=>report(0));}
const start=()=>{if(started)return;started=true;
const ready=async()=>{try{const response=await fetch('/usb-audio-next?nonce='+nonce);
if(await response.text()==='1'){play(1);return;}}catch(e){}setTimeout(ready,50);};ready();};
addEventListener('click',start,{once:true});addEventListener('keydown',start,{once:true});})();</script>""").encode()


def native_audio_page(codec='wav'):
    if codec not in ('wav','flac'):raise ValueError('unsupported audio fixture codec')
    page=b'''<!doctype html><meta charset="utf-8"><title>Native audio fixture</title>
<style>body{background:#18232d;color:#eff5fa;font:24px sans-serif}button{position:absolute;top:100px;width:260px;height:80px;font:24px sans-serif}#play{left:80px}#pause{left:380px}#replace{left:680px}#status{position:absolute;left:80px;top:220px}#phase{position:absolute;left:80px;top:340px;width:96px;height:32px;background:rgb(96,96,96)}</style>
<button id="play">Play real media</button><button id="pause">Pause</button><button id="replace">Reload source</button><p id="status">Ready</p><div id="phase" aria-label="Media state"></div>
<audio id="media" preload="auto" src="/native-tone.wav"></audio>
<script>const media=document.getElementById('media'),status=document.getElementById('status'),phase=document.getElementById('phase');
let started=false;
function render(){const state=media.ended?'Ended':!started?'Ready':media.paused?'Paused':'Playing';status.textContent=state;phase.style.backgroundColor=({Ended:'rgb(32,160,96)',Ready:'rgb(96,96,96)',Paused:'rgb(224,160,32)',Playing:'rgb(32,96,224)'})[state]}
document.getElementById('play').onclick=()=>{started=true;media.play().then(render).catch(e=>{status.textContent='Error '+e.name;phase.style.backgroundColor='rgb(224,32,32)'})};
document.getElementById('pause').onclick=()=>{media.pause();render()};
document.getElementById('replace').onclick=()=>{started=false;media.load();render()};
media.onplaying=render;media.onpause=render;media.onended=()=>{media.pause();render()};</script>'''
    return page.replace(b'/native-tone.wav',f'/native-tone.{codec}'.encode())


def native_video_page():
    # Same physical media controls and genuine state events as the audio gate.
    # No synthetic frames, poster, autoplay, timer or scheduling workaround.
    return native_audio_page().replace(b'Native audio fixture',b'Native video fixture').replace(
        b'<audio id="media" preload="auto" src="/native-tone.wav"></audio>',
        b'<video id="media" preload="auto" src="/native-motion.mp4" style="position:absolute;left:80px;top:440px;width:320px;height:180px"></video>')


def browser_video_close_page():
    return b'''<!doctype html><meta charset="utf-8"><title>Close playing video</title>
<style>body{margin:0;background:#18232d;color:white}button{position:absolute;left:24px;top:16px;width:160px;height:48px}video{position:absolute;left:24px;top:80px;width:320px;height:180px}</style>
<button id="play">Play before close</button><video id="media" preload="auto" src="/browser-video.mp4"></video>
<script>
const media=document.getElementById('media');let progress=false;
const mark=n=>performance.mark('aluminos.video-close.'+n);
media.onloadeddata=()=>mark('ready');media.onerror=()=>mark('error');
media.ontimeupdate=()=>{if(!progress&&media.currentTime>=0.25){progress=true;mark('playing')}};
media.onended=()=>mark('ended');
document.getElementById('play').onclick=()=>media.play().catch(()=>mark('error'));
</script>'''


def browser_audio_observation_page():
    page=browser_video_close_page().replace(b'Close playing video',b'A2000 HDMI/DP audio').replace(b'Play before close',b'Play audio/video').replace(b'aluminos.video-close.',b'aluminos.audio-observe.')
    if os.environ.get('ALUMINOS_PRIVATE_OBSERVATION_VIDEO'):
        return page.replace(b'width:320px;height:180px',b'width:960px;height:540px')
    return page.replace(b'preload="auto"',b'preload="auto" loop')


def browser_video_stability_page():
    return b'''<!doctype html><meta charset="utf-8"><title>Continuous GPU video</title>
<style>body{margin:0;background:#18232d}button{position:absolute;left:24px;top:16px;width:160px;height:48px}video{position:absolute;left:24px;top:80px;width:320px;height:180px}video:fullscreen{position:fixed;inset:0;width:100%;height:100%;object-fit:contain;background:black}</style>
<button id="play">Play fullscreen</button><video id="media" preload="auto" src="/browser-video-stability.mp4"></video>
<script>
const media=document.getElementById('media'),marked=new Set();
function mark(n){if(!marked.has(n)){marked.add(n);performance.mark('aluminos.video.'+n)}}
media.onloadeddata=()=>mark('ready');media.onplaying=()=>mark('playing');
media.ontimeupdate=()=>{if(media.currentTime>=1)mark('progress')};
media.onended=()=>mark('ended');media.onerror=()=>mark('error');
document.onfullscreenchange=()=>mark(document.fullscreenElement===media?'fullscreen-entered':'fullscreen-exited');
document.getElementById('play').onclick=async()=>{try{await media.requestFullscreen();await media.play()}catch(e){mark('error')}};
</script>'''


def browser_video_page():
    """Real H264/AAC playback, with milestones from media events only."""
    return b'''<!doctype html><meta charset="utf-8"><title>GPU video</title>
<style>body{margin:0;background:#18232d;color:white;font:20px sans-serif}button{position:absolute;left:24px;top:16px;width:160px;height:48px}video{position:absolute;left:24px;top:80px;width:320px;height:180px}p{position:absolute;left:24px;top:280px}video:fullscreen{position:fixed;inset:0;width:100%;height:100%;object-fit:contain;background:black}</style>
<button id="play">Play video</button><button id="pause" style="left:200px">Pause</button><button id="seek" style="left:376px">Seek start</button><button id="fullscreen" style="left:552px">Fullscreen</button><video id="media" preload="auto" src="/browser-video.mp4"></video><p id="status">Ready</p>
<script>
const media=document.getElementById('media'),status=document.getElementById('status');
const marked=new Set();
function mark(name){if(marked.has(name))return;marked.add(name);performance.mark('aluminos.video.'+name);status.textContent=name}
let phase='initial',manualSeek=false,finalFullscreen=false;
media.onloadeddata=()=>mark('ready');
media.onplaying=()=>mark(phase==='initial'?'playing':phase==='replay'?'replaying':'resumed');
media.ontimeupdate=()=>{if(phase==='initial'&&media.currentTime>=1)mark('progress');if(phase==='replay'&&media.currentTime>=0.5)mark('replay-progress')};
media.onpause=()=>{if(phase==='replay'&&!media.ended)mark('paused')};
media.onseeking=()=>{if(manualSeek)mark('seeking')};
media.onseeked=()=>{if(manualSeek){if(!media.paused||Math.abs(media.currentTime)>0.125)mark('error');else mark('seeked');manualSeek=false}};
media.onended=()=>mark(phase==='initial'?'ended':'replay-ended');media.onerror=()=>mark('error');
document.onfullscreenchange=()=>mark(document.fullscreenElement===media?(finalFullscreen?'final-fullscreen':'fullscreen-entered'):'fullscreen-exited');
document.getElementById('fullscreen').onclick=()=>{if(!marked.has('replay-ended')){mark('error');return}finalFullscreen=true;media.requestFullscreen().catch(()=>mark('error'))};
document.getElementById('play').onclick=async()=>{if(marked.has('seeked'))phase='resume';else if(marked.has('ended'))phase='replay';try{if(phase==='initial')await media.requestFullscreen();await media.play()}catch(e){mark('error')}};
document.getElementById('pause').onclick=()=>media.pause();
document.getElementById('seek').onclick=()=>{if(!media.paused||!marked.has('paused')){mark('error');return}manualSeek=true;media.currentTime=0};
</script>'''


def shell_navigation_page(nonce, page, visit):
    """Finite ordinary HTML; each successful response has fresh visible pixels."""
    if page not in ('a','b') or not 1 <= visit <= 127 or not re.fullmatch('[0-9a-f]{32}',nonce):
        raise ValueError('invalid navigation fixture identity')
    color=(32+visit,80+(visit*37)%160,96+(visit*53)%128)
    payload=('''<!doctype html><meta charset="utf-8"><title>Navigation %s response %d</title>
<style>*{box-sizing:border-box}body{margin:0;padding:32px;color:#182033;background:#f4f6fb;font:20px Arial,sans-serif}
h1{margin:0 0 16px;font-size:32px}#marker{position:fixed;right:16px;top:16px;width:40px;height:16px;background:rgb(%d,%d,%d)}
#edit-marker{position:fixed;right:16px;top:40px;width:40px;height:16px;background:rgb(180,0,0)}
#identity{padding:16px;background:#dceeff;border-left:12px solid #2468c4}label{position:absolute;left:32px;top:200px}
textarea{position:absolute;left:32px;top:230px;width:420px;height:120px;padding:12px;border:2px solid #61708a;background:white;color:#182033;font:28px Arial,sans-serif;resize:none}
output{position:absolute;left:32px;top:390px;white-space:pre-wrap}</style>
<div id="marker"></div><div id="edit-marker"></div><h1>Browser navigation %s</h1><div id="identity">Response %d<br>Nonce: %s</div>
<label for="source">Real document editor</label><textarea id="source"></textarea><output id="value">Value: </output>
<script>const source=document.getElementById('source');source.addEventListener('input',()=>{document.getElementById('value').textContent='Value: '+source.value;document.getElementById('edit-marker').style.backgroundColor=source.value==='n'?'rgb(17,196,139)':source.value==='nn'?'rgb(157,49,221)':'rgb(180,0,0)'})</script>
''' % (page,visit,*color,page,visit,nonce)).encode('utf-8')
    return payload,color


def usb_network_payload(nonce):
    if not re.fullmatch('[0-9a-f]{32}',nonce):raise ValueError('invalid USB network nonce')
    return ''.join(f'{nonce}:{i:06d}\n' for i in range(65536)).encode()


def usb_network_script(nonce):
    usb_network_payload(nonce)  # validate before embedding into JavaScript
    return ("""<script>(async()=>{let expected='';for(let i=0;i<65536;i++)expected+='"""+nonce+""":'+String(i).padStart(6,'0')+'\\n';
try{const response=await fetch('/usb-network-stream?nonce="""+nonce+"""');const text=await response.text();
await fetch('/usb-network-complete?nonce="""+nonce+"""&ok='+(text===expected?'1':'0'));}catch(e){await fetch('/usb-network-complete?nonce="""+nonce+"""&ok=0');}})();</script>""").encode()


def system_runner_page(nonce):
    if not re.fullmatch('[0-9a-f]{32}', nonce): raise ValueError('invalid system nonce')
    return ("""<!doctype html><meta charset="utf-8"><title>System runner</title>
<style>body{margin:32px;background:#f5f5f5;font:24px sans-serif}
button{width:240px;height:100px;background:rgb(41,91,137);color:white;border:0;font:24px sans-serif}</style>
<h1>AluminOS system interaction</h1><button id="check">Pointer, then Space</button><textarea id="typing" style="display:block;width:240px;height:100px;background:rgb(153,91,35)"></textarea><div style="height:1600px"></div>
<script>let clicks=0;const button=document.getElementById('check');
button.onclick=()=>{++clicks;button.style.backgroundColor=clicks===1?'rgb(47,151,89)':'rgb(131,61,157)';
fetch('/system-runner-result?nonce="""+nonce+"""&clicks='+clicks)};const typing=document.getElementById('typing');typing.onfocus=()=>fetch('/system-runner-focus?nonce="""+nonce+"""');typing.oninput=()=>{if(typing.value==='usb'||typing.value==='ab'){typing.style.backgroundColor='rgb(35,137,153)';fetch('/system-runner-text?nonce="""+nonce+"""&value='+typing.value)}};</script>""").encode()


def system_video_script(nonce):
    return ("""<video id="smoke" playsinline src="/native-motion.mp4"
style="position:absolute;left:300px;top:125px;width:320px;height:180px"></video>
<script>
const movie = document.getElementById('smoke');
movie.onended = () => {
    if (movie.videoWidth === 320 && movie.videoHeight === 180 && movie.currentTime >= 3 && !movie.muted && movie.volume > 0)
        fetch('/system-runner-video-ended?nonce="""+nonce+"""');
};
document.getElementById('check').addEventListener('click', () => movie.play(), {once:true});
</script>""").encode()


def websocket_accept(headers):
    key = headers.get('Sec-WebSocket-Key', '')
    tokens = {token.strip().lower() for field in headers.get_all('Connection', [])
              for token in field.split(',')}
    if (headers.get('Upgrade', '').lower() != 'websocket' or 'upgrade' not in tokens
            or headers.get_all('Sec-WebSocket-Version') != ['13']
            or headers.get_all('Sec-WebSocket-Key') != [key]
            or len(base64.b64decode(key, validate=True)) != 16):
        raise ValueError('invalid WebSocket upgrade')
    digest = hashlib.sha1((key + '258EAFA5-E914-47DA-95CA-C5AB0DC85B11').encode('ascii'))
    return base64.b64encode(digest.digest()).decode('ascii')


def echo_probe_frame(reader, writer, opcode, expected):
    # This fixture exchanges one short, unfragmented text frame and a normal close.
    size = len(expected)
    if reader.read(2) != bytes([0x80 | opcode, 0x80 | size]):
        raise ValueError('unexpected WebSocket frame header')
    mask = reader.read(4)
    data = reader.read(size)
    if len(mask) != 4 or bytes(byte ^ mask[i % 4] for i, byte in enumerate(data)) != expected:
        raise ValueError('unexpected WebSocket probe payload')
    writer.write(bytes([0x80 | opcode, size]) + expected)
    writer.flush()


def websocket_probe_script(nonce):
    return f"""<script>(() => {{
      const message = 'echo-{nonce}';
      const socket = new WebSocket('wss://' + location.host + '/ws-echo');
      let echoed = false;
      socket.onopen = () => socket.send(message);
      socket.onmessage = event => {{
        echoed = event.data === message;
        if (echoed) socket.close(1000, 'echo verified');
      }};
      socket.onclose = event => {{
        if (echoed && event.wasClean && event.code === 1000 && event.reason === 'echo verified')
          fetch('/ws-complete?nonce={nonce}');
      }};
    }})();</script>""".encode()


def browser_page(nonce):
    if len(nonce) != 32 or any(c not in '0123456789abcdef' for c in nonce):
        raise ValueError('invalid browser nonce')
    # One self-contained real document. The editors start empty; only actual
    # browser input events can populate the displayed values and status below.
    return ('''<!doctype html>
<html lang="en"><meta charset="utf-8"><title>AluminOS native browser</title>
<style>
* { box-sizing: border-box; }
body { margin: 0; padding: 32px; color: #182033; background: #f4f6fb;
       font: 20px Arial, sans-serif; }
h1 { margin: 0 0 16px; font-size: 32px; }
#identity { padding: 16px; background: #dceeff; border-left: 12px solid #2468c4; }
code { font: 16px monospace; }
#editors { display: flex; gap: 24px; margin-top: 32px; }
label { display: block; width: 420px; }
textarea { display: block; width: 100%; height: 120px; margin-top: 12px;
           padding: 12px; border: 2px solid #61708a; background: white;
           color: #182033; font: 28px Arial, sans-serif; resize: none; }
#status { margin-top: 24px; padding: 16px; background: #fff0c2; }
#values { white-space: pre-wrap; font: 22px monospace; }
#viewport { position: fixed; right: 16px; bottom: 16px; width: 40px; height: 16px; background: #7560c7; }
</style>
<h1>Ladybird on AluminOS</h1>
<div id="identity">Host HTTPS document<br>Nonce: <code id="nonce">''' + nonce + r'''</code></div>
<div id="editors">
<label>System IME<textarea id="source" spellcheck="false" aria-label="System IME"></textarea></label>
<label>System clipboard<textarea id="destination" spellcheck="false" aria-label="System clipboard"></textarea></label>
</div>
<div id="status">Waiting for typing and copy/paste</div><pre id="values"></pre><div id="viewport"></div>
<script>
const source = document.getElementById('source');
const destination = document.getElementById('destination');
function viewportChanged() {
  document.getElementById('viewport').style.backgroundColor =
    innerWidth === 840 && innerHeight === 568 ? '#20a090' :
    innerWidth === 960 && innerHeight === 668 ? '#7560c7' : '#ff0000';
}
window.addEventListener('resize', viewportChanged);
viewportChanged();
function changed() {
  document.getElementById('values').textContent =
    'Source: ' + source.value + '\nDestination: ' + destination.value;
  if (source.value === 'usb' || source.value === 'ab') fetch('/system-runner-text?nonce='+document.getElementById('nonce').textContent+'&value='+source.value);
  const matched = source.value === 'café' && destination.value === 'café';
  document.getElementById('status').textContent = matched ?
    'Both editors contain the same text' : 'Editing through native system services';
  document.getElementById('status').style.backgroundColor = matched ? '#c7eed4' : '#fff0c2';
}
source.addEventListener('focus',()=>fetch('/system-runner-focus?nonce='+document.getElementById('nonce').textContent));
source.addEventListener('beforeinput', event => { if (event.data === 'x' && source.value === '') event.preventDefault(); });
source.addEventListener('input', changed);
destination.addEventListener('input', changed);
source.addEventListener('focus', () => { document.getElementById('status').style.backgroundColor = '#e6d6ff'; });
destination.addEventListener('focus', () => { document.getElementById('status').style.backgroundColor = '#ffd6e7'; });
</script></html>
''').encode('utf-8')


def browser_progress_page(nonce):
    """Ordinary editable browser content with the existing rAF/JS/layout workload."""
    page=browser_page(nonce)
    script=(Path(__file__).resolve().parents[1]/'tests/desktop-ux/fixtures/window-progress.js').read_bytes()
    return page.replace(b'</html>',b'<script>'+script+b'</script></html>')


def browser_scroll_page(nonce):
    """Real wheel scrolling; viewport-relative bands work at any output mode."""
    return ('''<!doctype html><meta charset="utf-8"><title>GPU scroll qualification</title>
<style>html,body{margin:0}section{height:100vh;box-sizing:border-box;padding:96px 32px;color:white;font:32px sans-serif}
#top{background:#b02020}#middle{background:#209040}#bottom{background:#2040b0}
header{position:fixed;top:0;left:0;right:0;padding:16px;background:white;color:black;font:20px sans-serif}</style>
<header>Ladybird GPU scroll — wheel down / up / down. Nonce: '''+nonce+'''</header>
<section id="top">TOP — red</section><section id="middle">MIDDLE — green</section><section id="bottom">BOTTOM — blue</section>
<script>
let stage=0;
function mark(name){performance.mark('aluminos.scroll.'+name);performance.clearMarks('aluminos.scroll.'+name);}
requestAnimationFrame(()=>mark('ready'));
addEventListener('scroll',()=>{
 const bottom=document.documentElement.scrollHeight-innerHeight;
 if(stage===0 && bottom>0 && scrollY>=bottom-1){stage=1;mark('down');}
 else if(stage===1 && scrollY===0){stage=2;mark('up');}
 else if(stage===2 && scrollY>=bottom-1){stage=3;mark('final');}
});
</script>''').encode('utf-8')


def shell_input_page(nonce):
    """UI embedding revision hooks: final DOM state alone cannot admit edits."""
    page = browser_page(nonce)
    script = """<script>
const revision = document.createElement('div');
revision.style.cssText = 'position:fixed;right:16px;top:16px;width:40px;height:16px;background:rgb(180,0,0)';
revision.id = 'revision-check'; document.body.append(revision);
const transfer = document.createElement('div');
transfer.style.cssText = 'position:fixed;right:16px;top:40px;width:40px;height:16px;background:rgb(180,0,0)';
transfer.id = 'transfer-check'; document.body.append(transfer);
let focusVeto = false, selectionVeto = false;
let busyProof = null, busyCommits = 0;
source.addEventListener('beforeinput', event => {
  // Bounded fixture work lets a real VNC output event overlap an adopted key.
  // It creates no timer/checkpoint or retained task/root.
  if (event.data === 'b') {
    if (!busyProof) {
      busyProof = document.createElement('div'); busyProof.id = 'busy-input-proof';
      busyProof.style.cssText = 'position:fixed;right:16px;top:64px;width:40px;height:16px;background:rgb(180,0,0);pointer-events:none';
      document.body.append(busyProof);
    }
    const until = performance.now() + 40;
    for (let n = 0; n < 1000000 && performance.now() < until; ++n) {}
  }
  if (source.value !== '') return;
  const focus = event.data === 'r', selection = event.data === 's';
  if (focus) { destination.focus(); source.focus(); }
  if (selection) {
    const direction = source.selectionDirection;
    source.setSelectionRange(0, 0, direction === 'backward' ? 'forward' : 'backward');
    source.setSelectionRange(0, 0, direction);
  }
  if (focus || selection) setTimeout(() => {
    if (focus) focusVeto = source.value === '';
    if (selection) selectionVeto = source.value === '';
    revision.style.backgroundColor = focusVeto && selectionVeto ? 'rgb(32,160,144)' : focusVeto ? 'rgb(100,160,60)' : 'rgb(180,0,0)';
  }, 0);
});
function transferChanged() {
  transfer.style.backgroundColor = source.value === '你好' && destination.value === 'caf\u00e9' ? 'rgb(17,196,139)' :
    source.value === 'caf\u00e9' && destination.value === '你好' ? 'rgb(157,49,221)' : 'rgb(180,0,0)';
}
source.addEventListener('input', transferChanged); destination.addEventListener('input', transferChanged);
source.addEventListener('input', () => {
  if (!busyProof) return;
  ++busyCommits;
  busyProof.style.backgroundColor = source.value === 'b' && busyCommits === 1 ? 'rgb(32,160,144)' : 'rgb(180,0,0)';
});
</script>"""
    return page.replace(b'</html>', script.encode('utf-8') + b'</html>')


def latency_page(nonce):
    """Physical-input fixture shared by native and stock Linux browsers."""
    return (r'''<!doctype html><meta charset="utf-8"><title>Input latency fixture</title>
<style>
*{box-sizing:border-box}body{margin:0;background:#f4f6fb;color:#182033;font:20px sans-serif}
#marker{position:fixed;left:0;top:0;width:24px;height:24px;background:rgb(0,0,0);z-index:2}
main{margin:32px}h1{font-size:26px;margin:0 0 16px}textarea{display:block;width:800px;height:180px;font:24px monospace;resize:none}
#scroll{margin-top:24px;width:800px;height:280px;overflow-y:scroll;scroll-behavior:auto;background:white;border:2px solid #567}
.row{height:80px;padding:20px}.row:nth-child(odd){background:#dbeaff}
#count{position:fixed;top:0;left:32px;font:16px monospace;background:#fff}
</style><div id="marker"></div><output id="count">key=0 wheel=0 scroll-events=0 scroll=0</output>
<main><h1>Input latency fixture</h1><textarea id="text" aria-label="Key latency"></textarea><div id="scroll" tabindex="0" aria-label="Wheel latency"></div></main>
<script>
const text=document.getElementById('text'), panel=document.getElementById('scroll');
const marker=document.getElementById('marker'), count=document.getElementById('count');
let keys=0,wheels=0,scrolls=0,sequence=0;
for(let n=0;n<100;n++){const row=document.createElement('div');row.className='row';row.textContent='Scroll row '+n;panel.appendChild(row)}
function stamp(kind){sequence++;marker.style.backgroundColor='rgb('+(sequence&255)+','+((sequence>>8)&255)+','+kind+')';count.textContent='key='+keys+' wheel='+wheels+' scroll-events='+scrolls+' scroll='+panel.scrollTop;window.inputLatency={sequence,keys,wheels,scrolls,scrollTop:panel.scrollTop}}
text.addEventListener('input',()=>{keys++;stamp(64)});
panel.addEventListener('wheel',()=>{wheels++},{passive:true});
panel.addEventListener('scroll',()=>{scrolls++;stamp(128)});
window.inputLatency={sequence:0,keys:0,wheels:0,scrolls:0,scrollTop:0};
</script><meta name="fixture-nonce" content="''' + nonce + '">').encode()


STRESS_SUITES = ('TLS_AES_128_GCM_SHA256', 'TLS_AES_256_GCM_SHA384',
                 'TLS_CHACHA20_POLY1305_SHA256')


def stress_server(directory):
    # Python versions without SSLContext.set_ciphersuites still honor
    # OpenSSL's process-local TLS 1.3 system_default at library startup.
    suite = os.environ.get('ALUMINOS_STRESS_CIPHER', STRESS_SUITES[0])
    if suite not in STRESS_SUITES:
        raise ValueError('unsupported stress cipher')
    config = (Path(directory) / 'stress-openssl.cnf').resolve()
    if os.environ.get('OPENSSL_CONF') != str(config):
        config.write_text('openssl_conf=init\n[init]\nssl_conf=ssl\n[ssl]\n'
                          'system_default=policy\n[policy]\nMinProtocol=TLSv1.3\n'
                          f'Ciphersuites={suite}\n')
        os.execve(sys.executable, [sys.executable, *sys.orig_argv[1:]],
                  dict(os.environ, OPENSSL_CONF=str(config)))
    serve(directory, stress_gate=True)


def serve(directory, worker_gate=False, stress_gate=False, handshake_timeout=5, port=8443, shell_input=False, video=False, app_server=None, bind_address="127.0.0.1"):
    if app_server is not None:
        app_server = app_server_origin(app_server)
    directory = Path(directory)
    nonce = (directory / 'https-nonce').read_text()
    body = f'AluminOS HTTPS nonce={nonce}\n'.encode('ascii')
    profile_phase=(directory/'ext4-profile-phase').read_text().strip() if (directory/'ext4-profile-phase').exists() else None
    if profile_phase is not None:
        import ext4_profile
        ext4_profile.identity(nonce,profile_phase)
    audio_codec=(directory/'audio-codec').read_text().strip() if (directory/'audio-codec').exists() else 'wav'
    if audio_codec not in ('wav','flac'):raise ValueError('unsupported audio fixture codec')
    if video and hashlib.sha256((directory/'native-motion.mp4').read_bytes()).hexdigest()!='0e5a356f5733e44c174f48dd2cf3ef0480dd005058cdfae569841e2fdf5518b9':
        raise ValueError('video fixture identity mismatch')
    if stress_gate:
        stress_suite = os.environ.get('ALUMINOS_STRESS_CIPHER', STRESS_SUITES[0])
        def record_overlap():
            print(f'TLS STRESS parallel=32 suite={stress_suite} nonce={nonce}', flush=True)
        first_batch = threading.Barrier(32, action=record_overlap, timeout=25)
        overlap_complete = threading.Event()
    websocket_probe = (directory / "websocket-required").is_file()
    websocket_closed = threading.Event()
    navigation_visit=0
    navigation_lock=threading.Lock()
    proxy_enabled = app_server is not None or os.environ.get('ALUMINOS_DERP_ORIGIN') is not None
    class ShortRequestBody(Exception):
        pass
    stability=None
    if os.environ.get('ALUMINOS_VIDEO_STABILITY_MANIFEST'):
        from video_stability import load
        stability=load(os.environ['ALUMINOS_VIDEO_STABILITY_MANIFEST'])
    class Handler(http.server.BaseHTTPRequestHandler):
        protocol_version = "HTTP/1.1"
        def log_message(self, *args):
            pass
        def derp_proxy(self):
            origin = app_server if app_server is not None else os.environ.get('ALUMINOS_DERP_ORIGIN')
            if origin is None:
                return False
            if self.headers.get_all('Host') != ['aluminos.test']:
                self.send_error(400)
                return True
            import http.client
            if app_server is None:
                port = derp_origin(origin)
            lengths = self.headers.get_all('Content-Length', [])
            if self.headers.get('Transfer-Encoding') is not None or len(lengths)>1:
                self.send_error(400, 'Ambiguous request framing')
                return True
            try:
                length_text=lengths[0].strip() if lengths else '0'
                if not re.fullmatch(r'[0-9]+',length_text):
                    raise ValueError('invalid Content-Length')
                length=int(length_text)
            except ValueError:
                self.send_error(400, 'Invalid Content-Length')
                return True
            def body_chunks():
                remaining=length
                while remaining:
                    # Processing granularity only; total size comes from the
                    # request's exact framing, never an application-size cap.
                    chunk=self.rfile.read(min(65536,remaining))
                    if not chunk:
                        raise ShortRequestBody()
                    remaining-=len(chunk)
                    yield chunk
            body = body_chunks() if length else None
            headers = {k:v for k,v in self.headers.items()
                       if k.lower() not in ('host','connection','accept-encoding','content-length','transfer-encoding')}
            if lengths:
                headers['Content-Length']=length_text
            if app_server is None:
                connection = http.client.HTTPConnection('127.0.0.1', port, timeout=30)
            else:
                from urllib.parse import urlsplit
                upstream = urlsplit(app_server)
                if upstream.scheme == 'https':
                    connection = http.client.HTTPSConnection(upstream.hostname, upstream.port, timeout=None,
                        context=ssl.create_default_context())
                else:
                    connection = http.client.HTTPConnection(upstream.hostname, upstream.port, timeout=None)
            started = False
            timing = {'method': self.command, 'path': self.path, 'start_ns': time.monotonic_ns(),
                      'headers_ns': None, 'status': None, 'bytes': 0, 'complete': False}
            try:
                connection.request(self.command, self.path, body=body, headers=headers)
                response = connection.getresponse()
                timing.update(headers_ns=time.monotonic_ns(), status=response.status)
                self.send_response(response.status)
                started = True
                for key,value in response.getheaders():
                    if key.lower() not in ('connection','transfer-encoding','content-length'):
                        self.send_header(key,value)
                # The guest HTTP parser requires explicit framing. read1()
                # decodes upstream chunks, so reframe those decoded bytes.
                chunked = response.length is None
                if chunked:
                    self.send_header('Transfer-Encoding', 'chunked')
                else:
                    self.send_header('Content-Length', str(response.length))
                self.send_header('Connection','close')
                self.end_headers()
                print(f'DERP {self.command} {self.path} status={response.status}', flush=True)
                while chunk := response.read1(65536):
                    timing['bytes'] += len(chunk)
                    if chunked:
                        self.wfile.write(f'{len(chunk):x}\r\n'.encode() + chunk + b'\r\n')
                    else:
                        self.wfile.write(chunk)
                    self.wfile.flush()
                if chunked: self.wfile.write(b'0\r\n\r\n')
                timing['complete'] = True
            except ShortRequestBody:
                if not started:
                    self.send_error(400, 'Incomplete request body')
            except (BrokenPipeError, ConnectionResetError, TimeoutError):
                pass
            except (OSError, http.client.HTTPException):
                if app_server is None:
                    raise
                if not started:
                    self.send_error(502, 'Application server unavailable')
            finally:
                timing['end_ns'] = time.monotonic_ns()
                print('DERP-TIMING ' + json.dumps(timing, separators=(',', ':')), flush=True)
                connection.close()
                self.close_connection=True
            return True
        def do_POST(self):
            if not self.derp_proxy(): self.send_error(405)
        do_PUT = do_POST
        do_PATCH = do_POST
        do_DELETE = do_POST
        def do_GET(self):
            nonlocal navigation_visit
            if websocket_probe and self.path in ('/ws-echo', '/ws-complete?nonce=' + nonce):
                self.close_connection = True
                if self.headers.get_all('Host') != ['aluminos.test']:
                    self.send_error(400)
                    return
                if self.path == '/ws-echo':
                    try:
                        accept = websocket_accept(self.headers)
                    except ValueError:
                        self.send_error(400)
                        return
                    self.send_response(101)
                    self.send_header('Connection', 'Upgrade')
                    self.send_header('Upgrade', 'websocket')
                    self.send_header('Sec-WebSocket-Accept', accept)
                    self.end_headers()
                    echo_probe_frame(self.rfile, self.wfile, 1, ('echo-' + nonce).encode())
                    echo_probe_frame(self.rfile, self.wfile, 8, bytes([3, 232]) + b'echo verified')
                    websocket_closed.set()
                elif websocket_closed.is_set():
                    (directory / 'websocket-complete').write_text(nonce)
                    self.send_response(204)
                    self.send_header('Connection', 'close')
                    self.end_headers()
                else:
                    self.send_error(409)
                return
            # Explicit browser-test mode may coexist with a real app backend.
            # Keep only its finite controlled pages here; the desktop-client
            # gateway and every other app request retain ordinary proxy routing.
            if self.path.startswith('/usb-audio-'):
                if not shell_input or not usb_audio_fixture_enabled() or self.headers.get_all('Host')!=['aluminos.test']:
                    self.send_error(400);return
                if self.path=='/usb-audio-next?nonce='+nonce:
                    path=directory/'usb-audio-next.json';value=json.loads(path.read_text()) if path.exists() else {}
                    initial=0 if os.environ.get('ALUMINOS_USB_COMPOSITE') in ('audio-storage','audio-storage-pair') else 1
                    payload=str(value.get('cycle',initial) if value.get('nonce')==nonce else initial).encode()
                    self.send_response(200);self.send_header('Content-Length',str(len(payload)));self.send_header('Cache-Control','no-store');self.end_headers();self.wfile.write(payload);return
                match=re.fullmatch(r'/usb-audio-result\?nonce='+nonce+r'&cycle=([123])&ok=([01])',self.path)
                if not match:self.send_error(400);return
                cycle=int(match[1]);value={'nonce':nonce,'cycle':cycle,'ended':match[2]=='1'}
                path=directory/f'usb-audio-result-{cycle}.json';temporary=path.with_suffix('.tmp')
                temporary.write_text(json.dumps(value));temporary.replace(path)
                self.send_response(200);self.send_header('Content-Length','0');self.end_headers();return
            if self.path.startswith('/usb-network-'):
                if not shell_input or os.environ.get('ALUMINOS_USB_NETWORK')!='1' or self.headers.get_all('Host')!=['aluminos.test']:
                    self.send_error(400);return
                if self.path=='/usb-network-stream?nonce='+nonce:
                    payload=usb_network_payload(nonce)
                    self.send_response(200);self.send_header('Content-Type','text/plain');self.send_header('Content-Length',str(len(payload)));self.send_header('Cache-Control','no-store');self.end_headers()
                    self.wfile.write(payload[:4096]);self.wfile.flush()
                    pending=directory/'usb-network-started.pending';pending.write_text(json.dumps({'nonce':nonce,'bytes':len(payload),'prefix':4096})+'\n');pending.replace(directory/'usb-network-started.json')
                    until=time.monotonic()+30
                    while not (directory/'usb-network-release').exists():
                        if time.monotonic()>=until:return
                        time.sleep(.01)
                    self.wfile.write(payload[4096:]);self.wfile.flush();return
                if self.path in ('/usb-network-complete?nonce='+nonce+'&ok=1','/usb-network-complete?nonce='+nonce+'&ok=0'):
                    result={'nonce':nonce,'verified':self.path.endswith('ok=1'),'bytes':len(usb_network_payload(nonce))}
                    pending=directory/'usb-network-complete.pending';pending.write_text(json.dumps(result)+'\n');pending.replace(directory/'usb-network-complete.json')
                    self.send_response(200);self.send_header('Content-Length','0');self.end_headers();return
                self.send_error(400);return
            controlled_shell = shell_input and self.path in (
                '/shell-input', '/shell-navigation/a', '/shell-navigation/b', '/shell-navigation/pending', '/browser-progress', '/browser-scroll', '/browser-video', '/browser-video-close', '/browser-video.mp4', '/browser-video-stability', '/browser-video-stability.mp4', '/browser-audio-observation')
            if shell_input and self.path.startswith('/system-runner'):
                resource_checks = {f'/system-runner-tracker-{stage}.js?nonce={nonce}': stage for stage in ('control', 'blocked')}
                host = 'derpbird-pane.test' if self.path == '/system-runner-pane-left' or self.path in resource_checks else 'aluminos.test'
                if self.headers.get_all('Host') != [host]:
                    self.send_error(400); return
                if self.path == '/system-runner':
                    payload = system_runner_page(nonce)
                    if video: payload += system_video_script(nonce)
                    if os.environ.get("ALUMINOS_USB_NETWORK")=="1":payload+=usb_network_script(nonce)
                    if usb_audio_fixture_enabled():payload+=usb_audio_script(nonce)
                elif video and self.path in resource_checks:
                    stage = resource_checks[self.path]
                    (directory/f'derpbird-tracker-{stage}').write_text(nonce)
                    payload = b'window.derpbirdTrackerLoaded = true;'
                    self.send_response(200)
                    self.send_header('Content-Type', 'text/javascript')
                    self.send_header('Cache-Control', 'no-store')
                    self.send_header('Content-Length', str(len(payload)))
                    self.end_headers()
                    self.wfile.write(payload)
                    return
                elif video and self.path in ('/system-runner-pane-left', '/system-runner-pane-right', '/system-runner-pane-right?control'):
                    side = self.path.partition('?')[0].rsplit('-', 1)[1]
                    color = '#187d77' if side == 'left' else '#9c5341'
                    page = (f'<!doctype html><title>{side if side == "left" else "loading"} {nonce}</title>'
                            f'<style>html {{background:{color};color:white}} a {{display:block;width:180px;padding:20px 0;background:#ae9753}}</style>'
                            f'<h1>{side}</h1><p>{nonce}</p>')
                    if side == 'right':
                        control = self.path.endswith('?control')
                        stage = 'control' if control else 'blocked'
                        page += (f'<script src="https://derpbird-pane.test/system-runner-tracker-{stage}.js?nonce={nonce}"></script>'
                                 f'<script>if (Boolean(window.derpbirdTrackerLoaded) === {str(control).lower()}) '
                                 f'document.title = "{stage if control else "right"} {nonce}";</script>')
                        if not control:
                            page += (f'<a download href="/system-runner-download?nonce={nonce}">Download fixture</a>'
                                     '<script>if (window.derpbirdTrackerLoaded) document.querySelector("a").remove()</script>')
                    payload = page.encode()
                elif video and self.path == '/system-runner-download?nonce='+nonce:
                    payload = ('DerpBird download '+nonce+'\n').encode()
                    self.send_response(200)
                    self.send_header('Content-Type', 'application/octet-stream')
                    self.send_header('Content-Disposition', f'attachment; filename="derpbird-{nonce}.txt"')
                    self.send_header('Content-Length', str(len(payload)))
                    self.send_header('Cache-Control', 'no-store')
                    self.end_headers()
                    self.wfile.write(payload)
                    self.wfile.flush()
                    (directory/'derpbird-download-sent').write_text(nonce)
                    return
                elif video and self.path == '/system-runner-video-ended?nonce='+nonce:
                    (directory/'system-runner-video-ended').write_text(nonce)
                    payload = b'accepted'
                elif self.path.startswith('/system-runner-focus?'):
                    if self.path != '/system-runner-focus?nonce='+nonce:
                        self.send_error(400); return
                    (directory/'system-runner-focus.json').write_text(json.dumps(dict(nonce=nonce))+'\n')
                    payload = b'accepted'
                elif self.path.startswith('/system-runner-text?'):
                    if self.path not in ('/system-runner-text?nonce='+nonce+'&value=usb', '/system-runner-text?nonce='+nonce+'&value=ab'):
                        self.send_error(400); return
                    (directory/'system-runner-text.json').write_text(json.dumps(dict(nonce=nonce, value=self.path.rsplit('=',1)[1]))+'\n')
                    payload = b'accepted'
                else:
                    match = re.fullmatch(r'/system-runner-result\?nonce=([0-9a-f]{32})&clicks=([12])', self.path)
                    if not match or match[1] != nonce:
                        self.send_error(400); return
                    result = dict(nonce=nonce, clicks=int(match[2]))
                    pending = directory/'system-runner-result.pending'
                    pending.write_text(json.dumps(result)+'\n')
                    pending.replace(directory/'system-runner-result.json')
                    payload = b'accepted'
                self.send_response(200)
                self.send_header('Content-Type', 'text/html; charset=utf-8')
                if self.path == '/system-runner' and self.headers.get('Accept-Encoding') == 'gzip':
                    payload = gzip.compress(payload, mtime=0)
                    self.send_header('Content-Encoding', 'gzip')
                    print(f'BROWSER ENCODING gzip nonce={nonce}', flush=True)
                self.send_header('Content-Length', str(len(payload)))
                self.send_header('Cache-Control', 'no-store')
                self.end_headers(); self.wfile.write(payload); return
            if not controlled_shell and self.derp_proxy(): return
            if self.path.startswith('/ext4-profile'):
                if profile_phase is None or self.headers.get_all('Host')!=['aluminos.test']:
                    self.send_error(400);return
                if self.path=='/ext4-profile':
                    payload=ext4_profile.page(nonce,profile_phase)
                else:
                    try:
                        result=ext4_profile.accept(self.path,self.headers.get_all('Host'),self.headers.get_all('Cookie') or [],nonce,profile_phase)
                    except ValueError:
                        self.send_error(400);return
                    temporary=directory/'ext4-profile-result.tmp'
                    temporary.write_text(json.dumps(result)+'\n')
                    temporary.replace(directory/'ext4-profile-result.json')
                    payload=b'verified'
                self.send_response(200)
                self.send_header('Content-Type','text/html; charset=utf-8')
                self.send_header('Cache-Control','no-store')
                if self.path=='/ext4-profile' and profile_phase=='write':
                    self.send_header('Set-Cookie',f'server_token={nonce}; Max-Age=86400; Path=/; Secure; HttpOnly; SameSite=Strict')
                    self.send_header('Strict-Transport-Security','max-age=86400; includeSubDomains')
                self.send_header('Content-Length',str(len(payload)));self.send_header('Connection','close');self.end_headers()
                self.wfile.write(payload);self.close_connection=True
                print(f'EXT4 PROFILE phase={profile_phase} path={self.path} nonce={nonce}',flush=True)
                return
            browser_video = self.path in ('/browser-video', '/browser-video-close', '/browser-video.mp4', '/browser-video-stability', '/browser-video-stability.mp4', '/browser-audio-observation')
            if browser_video or self.path=='/native-motion.mp4' or (video and self.path=='/native-audio'):
                if not (shell_input if browser_video else video):self.send_error(404);return
                if self.headers.get_all('Host')!=['aluminos.test']:self.send_error(400);return
                media=self.path in ('/native-motion.mp4', '/browser-video.mp4', '/browser-video-stability.mp4')
                if browser_video:
                    if self.path.startswith('/browser-video-stability'):
                        if stability is None:self.send_error(404);return
                        payload=stability[1] if media else browser_video_stability_page()
                    elif self.path=='/browser-audio-observation':payload=browser_audio_observation_page()
                    elif media:
                        private=os.environ.get('ALUMINOS_PRIVATE_OBSERVATION_VIDEO')
                        payload=Path(private).read_bytes() if private else (Path(__file__).parent/'fixtures/native-video-av720p60.mp4').read_bytes()
                        if not private and hashlib.sha256(payload).hexdigest()!='cdfe256c649c40709fdc30bf6af208b7494beddab5e9774aaadef27227e7bffd':
                            raise ValueError('browser video fixture identity mismatch')
                    else:payload=browser_video_close_page() if self.path=='/browser-video-close' else browser_video_page()
                else:
                    payload=(directory/'native-motion.mp4').read_bytes() if media else native_video_page()
                code=200;start=0;end=len(payload)-1
                requested=self.headers.get('Range') if media else None
                if requested:
                    match=re.fullmatch(r'bytes=(\d+)-(\d*)',requested)
                    if not match or int(match[1])>=len(payload):self.send_error(416);return
                    start=int(match[1]);end=min(int(match[2]) if match[2] else end,end)
                    if end<start:self.send_error(416);return
                    code=206
                self.send_response(code)
                self.send_header('Content-Type','video/mp4' if media else 'text/html; charset=utf-8')
                if code==206:self.send_header('Content-Range',f'bytes {start}-{end}/{len(payload)}')
                self.send_header('Accept-Ranges','bytes');self.send_header('Content-Length',str(end-start+1))
                self.send_header('Connection','close');self.end_headers()
                self.wfile.write(payload[start:end+1]);self.close_connection=True
                print(f'NATIVE VIDEO {"MEDIA" if media else "PAGE"} path={self.path} response={code} bytes={end-start+1} nonce={nonce}',flush=True)
                return
            if self.path == '/shell-navigation/pending':
                if not shell_input:self.send_error(404);return
                if self.headers.get_all('Host') != ['aluminos.test']:self.send_error(400);return
                payload=b'<!doctype html><title>Pending navigation</title><p>Close this window while loading.</p>'
                self.send_response(200);self.send_header('Content-Type','text/html; charset=utf-8')
                self.send_header('Content-Length',str(len(payload)+1));self.send_header('Cache-Control','no-store')
                self.send_header('Connection','close');self.end_headers();self.wfile.write(payload);self.wfile.flush()
                print(f'NAVIGATION PENDING nonce={nonce}',flush=True)
                self.close_connection=True;self.connection.settimeout(60)
                try:
                    if self.rfile.read(1)==b'':print(f'NAVIGATION CANCELLED nonce={nonce}',flush=True)
                except (TimeoutError,OSError):pass
                return
            if self.path.startswith('/shell-navigation/'):
                if not shell_input or self.path not in ('/shell-navigation/a','/shell-navigation/b'):
                    self.send_error(404);return
                if self.headers.get_all('Host')!=['aluminos.test']:
                    self.send_error(400);return
                with navigation_lock:
                    if navigation_visit>=127:self.send_error(503);return
                    navigation_visit+=1;visit=navigation_visit
                page=self.path[-1];payload,color=shell_navigation_page(nonce,page,visit)
                self.send_response(200);self.send_header('Content-Type','text/html; charset=utf-8')
                self.send_header('Content-Length',str(len(payload)));self.send_header('Cache-Control','no-store')
                self.send_header('Connection','close');self.end_headers();self.wfile.write(payload);self.wfile.flush()
                print(f'NAVIGATION RESPONSE page={page} visit={visit} color={color[0]},{color[1]},{color[2]} nonce={nonce}',flush=True)
                return
            if self.path in ('/native-audio','/native-tone.wav','/native-tone.flac') and self.headers.get_all('Host')==['aluminos.test']:
                tone=self.path!='/native-audio'
                payload=(directory/'native-tone.flac').read_bytes() if self.path=='/native-tone.flac' else native_audio_tone(96000 if os.environ.get('ALUMINOS_USB_COMPOSITE') in ('audio-storage','audio-storage-pair') else 24000) if tone else native_audio_page(audio_codec)
                code=200;start=0;end=len(payload)-1
                requested=self.headers.get('Range') if tone else None
                if requested:
                    match=re.fullmatch(r'bytes=(\d+)-(\d*)',requested)
                    if not match or int(match[1])>=len(payload):self.send_error(416);return
                    start=int(match[1]);end=min(int(match[2]) if match[2] else end,end)
                    if end<start:self.send_error(416);return
                    code=206
                self.send_response(code)
                self.send_header('Content-Type','audio/flac' if self.path=='/native-tone.flac' else 'audio/wav' if tone else 'text/html; charset=utf-8')
                if code==206:self.send_header('Content-Range',f'bytes {start}-{end}/{len(payload)}')
                self.send_header('Accept-Ranges','bytes')
                self.send_header('Content-Length',str(end-start+1));self.send_header('Connection','close')
                self.end_headers();self.wfile.write(payload[start:end+1]);self.close_connection=True
                print(f'NATIVE AUDIO {"TONE" if tone else "PAGE"} codec={audio_codec} path={self.path} response={code} bytes={end-start+1} nonce={nonce}',flush=True)
                return
            if os.environ.get('ALUMINOS_PAGE_LOAD') == '1' and self.path == '/page-load-blank' and self.headers.get_all('Host') == ['aluminos.test']:
                payload=b'<!doctype html><title>Ready</title>'
                self.send_response(200)
                self.send_header('Content-Type','text/html; charset=utf-8')
                self.send_header('Content-Length',str(len(payload)))
                self.send_header('Connection','close')
                self.end_headers()
                self.wfile.write(payload)
                self.close_connection=True
                print(f'PAGE-LOAD BLANK nonce={nonce}',flush=True)
                return
            if self.path.startswith("/stress") and not stress_gate:
                self.send_error(400)
                return
            if stress_gate and self.path in ('/stress', '/stress-cancel'):
                if self.connection.version() != 'TLSv1.3' or self.connection.cipher()[0] != stress_suite:
                    raise ValueError('unexpected negotiated stress cipher')
                if not overlap_complete.is_set():
                    first_batch.wait()
                    overlap_complete.set()
            if self.path == '/stress-pending' and self.headers.get_all('Host') == ['aluminos.test']:
                print(f'PENDING nonce={nonce}', flush=True)
                self.close_connection = True
                try:
                    self.rfile.read(1)
                except (TimeoutError, OSError):
                    pass
                return
            if (worker_gate or self.path in ('/smp-panic', '/stress-cancel')) and self.path in ('/smp-cancel', '/smp-panic', '/stress-cancel') and self.headers.get_all('Host') == ['aluminos.test']:
                print(f'GET {self.path} host=aluminos.test nonce={nonce}', flush=True)
                self.send_response(200)
                self.send_header('Transfer-Encoding', 'chunked')
                self.end_headers()
                self.wfile.write(b'1\r\na\r\n' * 512)
                self.wfile.flush()
                print(f'PARTIAL {self.path} chunks=512 nonce={nonce}', flush=True)
                # No terminating chunk or EOF until cancellation/finite timeout.
                # The guest must cancel before another network poll can observe
                # the timeout. Its retained batch deliberately prevents polling.
                self.close_connection = True
                try:
                    self.rfile.read(1)
                except (TimeoutError, OSError):
                    pass
                return
            if self.path in ('/shell-input','/browser-progress', '/browser-scroll') and not shell_input:
                self.send_error(400)
                return
            if self.path not in ('/aluminos', '/browser', '/stress', '/input-latency', '/shell-input', '/browser-progress', '/browser-scroll') or self.headers.get_all('Host') != ['aluminos.test']:
                self.send_error(400)
                return
            is_browser = self.path in ('/browser', '/input-latency', '/shell-input', '/browser-progress', '/browser-scroll')
            payload = browser_scroll_page(nonce) if self.path == '/browser-scroll' else browser_progress_page(nonce) if self.path == '/browser-progress' else shell_input_page(nonce) if self.path == '/shell-input' else latency_page(nonce) if self.path == '/input-latency' else browser_page(nonce) if is_browser else body
            if self.path == '/browser' and websocket_probe and not websocket_closed.is_set():
                payload += websocket_probe_script(nonce)
            if self.path=='/browser' and os.environ.get('ALUMINOS_USB_NETWORK')=='1':payload+=usb_network_script(nonce)
            if self.path=='/browser' and usb_audio_fixture_enabled():payload+=usb_audio_script(nonce)
            print(f'GET {self.path} host=aluminos.test nonce={nonce}', flush=True)
            if worker_gate:
                # Test-only coordination: the QMP owner releases the response
                # only after real guest input validation, never synthetic events.
                deadline = time.monotonic() + 10
                while not (directory / 'smp-input-complete').is_file():
                    if time.monotonic() >= deadline:
                        raise TimeoutError('SMP guest input did not complete')
                    time.sleep(0.01)
            self.send_response(200)
            self.send_header('Content-Type', 'text/html; charset=utf-8' if is_browser else 'text/plain')
            self.send_header('Content-Length', str(len(payload)))
            self.send_header('Connection', 'close')
            self.end_headers()
            self.wfile.write(payload)
            self.wfile.flush()
            print(f'{"BROWSER RESPONSE" if is_browser else "STRESS RESPONSE" if self.path == "/stress" else "RESPONSE"} 200 nonce={nonce}', flush=True)
    # Reuse closed connections in TIME_WAIT, never a live listener. No
    # SO_REUSEPORT: an active competing fixture must still fail to bind.
    class Threads(http.server.ThreadingHTTPServer):
        daemon_threads = True
        request_queue_size = 32
    class Server(Threads if stress_gate or proxy_enabled else http.server.HTTPServer):
        allow_reuse_address = True
        def get_request(self):
            sock, address = super().get_request()
            sock.settimeout(handshake_timeout)
            if proxy_enabled or stress_gate:
                return sock,address
            return self.handshake(sock),address
        def handshake(self,sock):
            try:
                return context.wrap_socket(sock, server_side=True)
            except Exception as error:
                print(f'TLS handshake failed: {type(error).__name__}: {error}', file=sys.stderr, flush=True)
                sock.close()
                raise
        def process_request_thread(self,request,address):
            # A stalled handshake must not block acceptance of the other
            # connections in the same 32-client stress batch or proxy session.
            if proxy_enabled or stress_gate:
                try:
                    request=self.handshake(request)
                except Exception:
                    return
            super().process_request_thread(request,address)
    context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    context.minimum_version = ssl.TLSVersion.TLSv1_2
    context.load_cert_chain(directory / 'server.pem', directory / 'server.key')
    with Server((bind_address, port), Handler) as server:
        (directory / 'ready').write_text(f'{os.getpid()}\n')
        server.serve_forever(poll_interval=0.05)

def dates(directory):
    directory = Path(directory)
    # Decode the actual certificates loaded by the fixture, not issue-time guesses.
    # The CA PEM must be the same DER root carried by the guest boot module.
    if ssl.PEM_cert_to_DER_cert((directory / 'ca.pem').read_text()) != (directory / 'https-root.der').read_bytes():
        raise ValueError('CA PEM/guest DER mismatch')
    result = []
    for name in ['server.pem', 'ca.pem']:
        cert = ssl._ssl._test_decode_cert(str(directory / name))
        result.append([int(ssl.cert_time_to_seconds(cert[field])) for field in ['notBefore', 'notAfter']])
    print(json.dumps(result))

if __name__ == '__main__':
    {'prepare': prepare, 'serve': serve, 'serve_browser_video': lambda d: serve(d, handshake_timeout=30, shell_input=True, video=True), 'serve_browser': lambda d: serve(d, handshake_timeout=30, shell_input=True), 'serve_audio':lambda d:serve(d,handshake_timeout=30,port=18443), 'serve_video':lambda d:serve(d,handshake_timeout=30,port=18443,video=True), 'serve_desktop_media':serve_desktop_media, 'serve_desktop_client':serve_desktop_client, 'serve_system_desktop':lambda d:serve_desktop_client(d,port=8443,shell_input=True), 'serve_worker': lambda d: serve(d, True), 'serve_stress': stress_server, 'dates': dates}[sys.argv[1]](sys.argv[2])
