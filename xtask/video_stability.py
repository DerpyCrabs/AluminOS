"""Authenticate the finite long-playback fixture before starting a VM/server."""
import hashlib
import json
from pathlib import Path


def load(path):
    path=Path(path).resolve(strict=True)
    data=json.loads(path.read_text())
    if (data.get('schema'),data.get('seconds'),data.get('fps'),data.get('width'),data.get('height'),data.get('media'))!=(1,180,60,1280,720,'video.mp4'):
        raise ValueError('unsupported video stability fixture')
    media=path.parent/'video.mp4'
    payload=media.read_bytes()
    if len(payload)!=data['bytes'] or hashlib.sha256(payload).hexdigest()!=data['sha256']:
        raise ValueError('video stability fixture identity mismatch')
    if data.get('timeline',{}).get('frames')!=10800 or data.get('audio_frames')!=8640000:
        raise ValueError('incomplete video stability timeline proof')
    return data,payload
