"""Authenticate the finite long-playback fixture before starting a VM/server."""
import hashlib
import json
from pathlib import Path


def load(path):
    path=Path(path).resolve(strict=True)
    data=json.loads(path.read_text())
    seconds = data.get('seconds')
    if seconds not in (180, 300) or (data.get('schema'),data.get('fps'),data.get('width'),data.get('height'),data.get('media'))!=(1,60,1280,720,'video.mp4'):
        raise ValueError('unsupported video stability fixture')
    media=path.parent/'video.mp4'
    payload=media.read_bytes()
    if len(payload)!=data['bytes'] or hashlib.sha256(payload).hexdigest()!=data['sha256']:
        raise ValueError('video stability fixture identity mismatch')
    if data.get('timeline',{}).get('frames')!=seconds * 60 or not seconds * 48000 <= data.get('audio_frames', 0) < seconds * 48000 + 1024:
        raise ValueError('incomplete video stability timeline proof')
    return data,payload
