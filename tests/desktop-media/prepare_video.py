#!/usr/bin/env python3
"""Generate a real H.264/AAC fixture and independent host decode in ignored output.

The supplied encoder is a host tool, never part of the guest closure. Preserve
all intermediate data and refuse to reuse an output directory or media file.
"""
import argparse
import hashlib
import json
import subprocess
from pathlib import Path

WIDTH, HEIGHT, FPS, SECONDS = 320, 180, 8, 4
PALETTE = ((224, 32, 32), (32, 208, 32), (32, 32, 224), (224, 208, 32))


def frame(index):
    pixels = bytearray()
    phase = index // FPS
    square_x = index * 9 % (WIDTH - 32)
    for y in range(HEIGHT):
        for x in range(WIDTH):
            color = PALETTE[((y // 90) * 2 + x // 160 + phase) % 4]
            if square_x <= x < square_x + 32 and 74 <= y < 106:
                color = (240, 240, 240)
            pixels.extend(color)
    return pixels


def prepare(output, encoder, audio):
    root = Path(__file__).resolve().parents[2]
    output = output.resolve()
    if not any(output.is_relative_to(root / name) for name in ('target', 'artifacts')):
        raise ValueError('output must stay in checkout-root target/ or artifacts/')
    # Resolve required inputs before creating output; never modify them.
    encoder, audio = encoder.resolve(strict=True), audio.resolve(strict=True)
    output.mkdir(parents=True, exist_ok=False)
    source = output / 'source.rgb'
    with source.open('xb') as sink:
        for index in range(FPS * SECONDS):
            sink.write(frame(index))
    video = output / 'arm-motion.mp4'
    encode = [str(encoder), '-nostdin', '-hide_banner', '-n', '-threads', '1',
              '-f', 'rawvideo', '-pixel_format', 'rgb24', '-video_size', '320x180',
              '-framerate', str(FPS), '-i', str(source), '-i', str(audio),
              '-c:v', 'libx264', '-threads:v', '1', '-profile:v', 'baseline',
              '-pix_fmt', 'yuv420p', '-preset', 'ultrafast', '-crf', '18',
              '-c:a', 'aac', '-b:a', '128k', '-movflags', '+faststart',
              '-t', str(SECONDS), str(video)]
    decode = [str(encoder), '-nostdin', '-hide_banner', '-n', '-threads', '1',
              '-i', str(video), '-map', '0:v:0', '-pix_fmt', 'rgb24',
              '-f', 'rawvideo', str(output / 'decoded.rgb')]
    audio_decode = [str(encoder), '-nostdin', '-hide_banner', '-n', '-threads', '1',
                    '-i', str(video), '-map', '0:a:0', '-acodec', 'pcm_s16le',
                    '-ar', '44100', str(output / 'decoded.wav')]
    records = {'width': WIDTH, 'height': HEIGHT, 'fps': FPS, 'seconds': SECONDS,
               'frames': FPS * SECONDS, 'commands': [encode, decode, audio_decode],
               'encoder': str(encoder), 'audio': str(audio)}
    (output / 'commands.json').write_text(json.dumps(records, indent=2) + '\n')
    for name, command in zip(('encode', 'decode', 'audio-decode'), records['commands']):
        with (output / (name + '.log')).open('xb') as log:
            subprocess.run(command, stdout=log, stderr=subprocess.STDOUT, check=True)
    expected_bytes = WIDTH * HEIGHT * 3 * FPS * SECONDS
    if (output / 'decoded.rgb').stat().st_size != expected_bytes:
        raise ValueError('independent decode did not produce all video frames')
    records['inputs'] = {str(path): {'bytes': path.stat().st_size,
                         'sha256': hashlib.sha256(path.read_bytes()).hexdigest()}
                        for path in (encoder, audio, source, video,
                                     output / 'decoded.rgb', output / 'decoded.wav')}
    (output / 'manifest.json').write_text(json.dumps(records, indent=2) + '\n')
    return records


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('output', type=Path)
    parser.add_argument('--encoder', type=Path, required=True)
    parser.add_argument('--audio', type=Path, required=True)
    args = parser.parse_args()
    print(json.dumps(prepare(args.output, args.encoder, args.audio), indent=2))
