#!/usr/bin/env python3
"""Mux pinned 720p60 H264 and AAC fixtures without re-encoding either stream."""
import argparse
import hashlib
import json
from pathlib import Path
import subprocess


def prepare(output, encoder):
    root = Path(__file__).resolve().parents[2]
    output = output.resolve()
    if not output.is_relative_to(root / 'target'):
        raise ValueError('generated output must stay under target/')
    fixtures = root / 'xtask/fixtures'
    video = fixtures / 'native-video-720p60.mp4'
    audio = fixtures / 'native-motion.mp4'
    catalog = json.loads(video.with_suffix('.json').read_text())
    audio_catalog = json.loads(audio.with_suffix('.json').read_text())
    for path, metadata in ((video, catalog), (audio, audio_catalog)):
        if hashlib.sha256(path.read_bytes()).hexdigest() != metadata['sha256']:
            raise ValueError('fixture input identity changed')
    output.mkdir(parents=True, exist_ok=False)
    target = output / 'native-video-av720p60.mp4'
    command = [str(encoder.resolve(strict=True)), '-nostdin', '-v', 'error', '-n',
               '-i', str(video), '-i', str(audio), '-map', '0:v:0', '-map', '1:a:0',
               '-c', 'copy', '-map_metadata', '-1', '-movflags', '+faststart', str(target)]
    with (output / 'mux.log').open('wb') as log:
        subprocess.run(command, stdout=log, stderr=subprocess.STDOUT, check=True)
    # Decode the audio independently: codec presence alone does not prove sound.
    pcm = output / 'decoded.s16'
    decode = [str(encoder), '-nostdin', '-v', 'error', '-n', '-i', str(target),
              '-map', '0:a:0', '-ar', '48000', '-ac', '2', '-f', 's16le', str(pcm)]
    subprocess.run(decode, check=True)
    samples = pcm.read_bytes()
    if not 48000 * 4 * 4 <= len(samples) <= 48000 * 4 * 4.1 or not any(samples):
        raise ValueError('audio fixture lacks four seconds of nonzero stereo PCM')
    metadata = dict(catalog, format='H.264 High BT.709 B-frames + AAC stereo',
                    bytes=target.stat().st_size, sha256=hashlib.sha256(target.read_bytes()).hexdigest(),
                    generator='tests/desktop-media/prepare_gpu_av.py',
                    video_source_sha256=catalog['sha256'], audio_source_sha256=audio_catalog['sha256'],
                    audio=dict(codec='aac', decoded_rate=48000, channels=2, decoded_frames=len(samples)//4,
                               decoded_sha256=hashlib.sha256(samples).hexdigest()))
    target.with_suffix('.json').write_text(json.dumps(metadata, indent=2)+'\n')
    (output / 'commands.json').write_text(json.dumps([command, decode], indent=2)+'\n')
    print(json.dumps(metadata))


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('output', type=Path)
    parser.add_argument('--encoder', type=Path, required=True)
    args = parser.parse_args()
    prepare(args.output, args.encoder)
