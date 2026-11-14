# SPDX-License-Identifier: MIT
"""Page-driven ext4 persistence evidence, independent of browser storage internals."""
import json
import re
from urllib.parse import parse_qs, urlsplit


def identity(nonce, phase):
    if not re.fullmatch('[0-9a-f]{32}', nonce) or phase not in ('write', 'read'):
        raise ValueError('invalid profile fixture identity')


def page(nonce, phase):
    identity(nonce, phase)
    return ('''<!doctype html><meta charset="utf-8"><title>EXT4 profile pending</title>
<style>body{margin:0;background:#800000;color:white;font:32px sans-serif}h1{padding:30px}</style>
<h1 id="status">Checking persistent browser storage</h1><script>
(async()=>{try{
const nonce="'''+nonce+'''",phase="'''+phase+'''",key="aluminos.ext4.restart";
const previous=localStorage.getItem(key);
if(phase==="write"){
 if(previous===nonce)throw Error("write phase was already executed");
 localStorage.setItem(key,nonce);
 document.cookie="client_token="+nonce+"; Max-Age=86400; Path=/; Secure; SameSite=Strict";
 // Upstream CookieJar batches persistence on a 30-second timer. Exercise that
 // real policy; do not invoke a testing-only database flush from JavaScript.
 await new Promise(resolve=>setTimeout(resolve,31000));
}else if(previous!==nonce)throw Error("localStorage did not survive restart");
if(localStorage.getItem(key)!==nonce||!document.cookie.split("; ").includes("client_token="+nonce))
 throw Error("cookie/localStorage mismatch");
document.title="EXT4 profile "+phase+" verified";
document.body.style.background="#008040";document.getElementById("status").textContent=document.title;
await new Promise(resolve=>requestAnimationFrame(()=>requestAnimationFrame(resolve)));
const response=await fetch("/ext4-profile/result?phase="+phase+"&value="+encodeURIComponent(localStorage.getItem(key)));
if(!response.ok)throw Error("host rejected result");
}catch(error){document.title="EXT4 profile FAILED";document.body.style.background="#800000";
document.getElementById("status").textContent=String(error)}})();</script>''').encode()


def accept(path, hosts, cookies, nonce, phase):
    identity(nonce, phase)
    target = urlsplit(path)
    if (hosts != ['aluminos.test'] or target.path != '/ext4-profile/result'
            or target.fragment or target.scheme or target.netloc
            or parse_qs(target.query, strict_parsing=True) != {'phase': [phase], 'value': [nonce]}
            or len(cookies) != 1):
        raise ValueError('invalid profile result identity')
    fields = cookies[0].split('; ')
    owned=[field for field in fields if field.split('=',1)[0] in ('client_token','server_token')]
    if len(owned) != 2 or set(owned) != {'client_token='+nonce, 'server_token='+nonce}:
        raise ValueError('browser did not send both persisted cookies')
    return {'version': 1, 'phase': phase, 'nonce': nonce, 'local_storage': nonce,
            'client_cookie': nonce, 'server_cookie': nonce}


def verify_result(path, nonce, phase):
    expected = accept('/ext4-profile/result?phase='+phase+'&value='+nonce,
                      ['aluminos.test'], ['client_token='+nonce+'; server_token='+nonce], nonce, phase)
    if json.loads(path.read_text()) != expected:
        raise ValueError('missing or mismatched page result')


def verify_pixels(path):
    # Validate rendered success, not a title/HTTP marker alone.
    from PIL import Image
    image = Image.open(path).convert('RGB')
    width, height = image.size
    if width < 640 or height < 480:
        raise ValueError('profile capture dimensions')
    for x, y in ((width//4,height//2),(width//2,height//2),(3*width//4,3*height//4)):
        if image.getpixel((x,y)) != (0,128,64):
            raise ValueError('profile success page was not rendered')


if __name__ == '__main__':
    import argparse
    from pathlib import Path
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('directory', type=Path)
    parser.add_argument('nonce')
    parser.add_argument('phase', choices=('write','read'))
    args = parser.parse_args()
    verify_result(args.directory/'https/ext4-profile-result.json', args.nonce, args.phase)
    captures = sorted(args.directory.glob('browser-google-*.ppm'))
    if not captures: raise ValueError('missing final profile capture')
    verify_pixels(captures[-1])
