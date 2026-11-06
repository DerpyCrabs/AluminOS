#!/usr/bin/env python3
"""Generate the deterministic 720p60 H264 fixture and an independent pixel oracle."""
import argparse
import hashlib
import json
from pathlib import Path
import subprocess
from prepare_video import PALETTE


def frame(index):
    phase=index//60
    square_x=index*9 % 288
    pixels=bytearray()
    for y in range(180):
        quadrant=(y//90)*2
        row=bytearray(bytes(PALETTE[(quadrant+phase)%4])*160 + bytes(PALETTE[(quadrant+phase+1)%4])*160)
        if 74<=y<106:
            row[square_x*3:(square_x+32)*3]=bytes((240,240,240))*32
        pixels.extend(row)
    return pixels


def prepare(output, encoder):
    root = Path(__file__).resolve().parents[2]
    output = output.resolve()
    if not output.is_relative_to(root / 'target'):
        raise ValueError('generated output must be under ignored target/')
    encoder = encoder.resolve(strict=True)
    output.mkdir(parents=True, exist_ok=False)
    source = output / 'source.rgb'
    with source.open('xb') as sink:
        for index in range(240):
            sink.write(frame(index))
    video = output / 'native-video-720p60.mp4'
    encode = [str(encoder), '-nostdin', '-v', 'error', '-n', '-f', 'rawvideo',
              '-pixel_format', 'rgb24', '-video_size', '320x180', '-framerate', '60',
              '-i', str(source), '-an', '-vf',
              'scale=1280:720:flags=neighbor:out_color_matrix=bt709:out_range=tv',
              '-c:v', 'libx264', '-threads:v', '1', '-preset', 'veryfast',
              '-profile:v', 'high', '-pix_fmt', 'yuv420p', '-bf', '2', '-g', '60',
              '-crf', '18', '-colorspace', 'bt709', '-color_primaries', 'bt709',
              '-color_trc', 'bt709', '-color_range', 'tv', '-map_metadata', '-1',
              '-movflags', '+faststart', str(video)]
    decoded = output / 'decoded.rgb'
    decode = [str(encoder), '-nostdin', '-v', 'error', '-n', '-threads', '1',
              '-i', str(video), '-vf', 'scale=320:180:in_color_matrix=bt709',
              '-pix_fmt', 'rgb24', '-f', 'rawvideo', str(decoded)]
    for name, command in (('encode', encode), ('decode', decode)):
        with (output / (name + '.log')).open('xb') as log:
            subprocess.run(command, check=True, stdout=log, stderr=subprocess.STDOUT)
    raw = decoded.read_bytes()
    if len(raw) != 240 * 320 * 180 * 3:
        raise ValueError('independent decoder did not produce 240 frames')
    last = raw[-320 * 180 * 3:]
    points = [(40, 30), (240, 30), (40, 150), (240, 150)]
    metadata = dict(format='H.264 High yuv420p BT.709, B-frames, no audio',
                    width=1280, height=720, fps=60, seconds=4, frames=240,
                    bytes=video.stat().st_size, sha256=hashlib.sha256(video.read_bytes()).hexdigest(),
                    generator='tests/desktop-media/prepare_gpu_video.py',
                    final_rgb=[list(last[(y*320+x)*3:(y*320+x)*3+3]) for x,y in points])
    (output / 'native-video-720p60.json').write_text(json.dumps(metadata, indent=2)+'\n')
    (output / 'generation.json').write_text(json.dumps(dict(commands=[encode,decode],
        inputs={str(p):hashlib.sha256(p.read_bytes()).hexdigest() for p in (encoder,source,decoded)}),indent=2)+'\n')
    print(json.dumps(metadata))


if __name__ == '__main__':
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument('output',type=Path)
    parser.add_argument('--encoder',type=Path,required=True)
    args=parser.parse_args()
    prepare(args.output,args.encoder)
