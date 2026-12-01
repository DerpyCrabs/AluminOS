#!/usr/bin/env python3
"""Build an uninterrupted 720p60 H264/AAC qualification stream."""
import argparse
from fractions import Fraction
import hashlib
import json
from pathlib import Path
import subprocess


def verify_timeline(frames, seconds=180):
    stamps = [Fraction(frame['best_effort_timestamp_time']) for frame in frames]
    expected = seconds * 60
    if len(stamps) != expected:
        raise ValueError(f'expected {expected} decoded video frames, got {len(stamps)}')
    # ffprobe prints timestamps at microsecond precision; do not accumulate
    # rounded frame durations across the clip or accept a reset at each GOP.
    if any(abs(stamp - Fraction(index, 60)) > Fraction(1, 1000000)
           for index, stamp in enumerate(stamps)):
        raise ValueError('video timeline is discontinuous or not 60 fps')
    if any((frame.get('width'), frame.get('height')) != (1280, 720) for frame in frames):
        raise ValueError('decoded video extent changed')
    return dict(frames=len(stamps), first_pts=str(stamps[0]), last_pts=str(stamps[-1]))


def prepare(output, encoder, probe, seconds=180):
    root = Path(__file__).resolve().parents[2]
    output = output.resolve()
    if not output.is_relative_to(root / 'target'):
        raise ValueError('generated output must stay under target/')
    source = root / 'xtask/fixtures/native-video-720p60.mp4'
    catalog = json.loads(source.with_suffix('.json').read_text())
    if hashlib.sha256(source.read_bytes()).hexdigest() != catalog['sha256']:
        raise ValueError('video source identity mismatch')
    encoder, probe = encoder.resolve(strict=True), probe.resolve(strict=True)
    output.mkdir(parents=True, exist_ok=False)
    video = output / 'video.mp4'
    commands = []
    def run(command, destination):
        commands.append(command)
        with destination.open('wb') as stream:
            subprocess.run(command, stdout=stream, stderr=subprocess.PIPE, check=True)
    # Only the visual pattern repeats. The container has one continuous PTS
    # timeline; the browser neither loops nor seeks nor recreates its decoder.
    run([str(encoder), '-nostdin', '-v', 'error', '-n', '-stream_loop', '-1',
         '-i', str(source), '-f', 'lavfi', '-i', 'sine=frequency=440:sample_rate=48000',
         '-t', str(seconds), '-frames:v', str(seconds * 60), '-map', '0:v:0', '-map', '1:a:0', '-c:v', 'copy',
         '-c:a', 'aac', '-b:a', '96k', '-ac', '2', '-map_metadata', '-1',
         '-movflags', '+faststart', str(video)], output / 'encode.log')
    run([str(probe), '-v', 'error', '-select_streams', 'v:0', '-show_frames',
         '-show_entries', 'frame=best_effort_timestamp_time,width,height', '-of', 'json',
         str(video)], output / 'video-frames.json')
    timeline = verify_timeline(json.loads((output / 'video-frames.json').read_text())['frames'], seconds)
    run([str(encoder), '-nostdin', '-v', 'error', '-i', str(video), '-map', '0:a:0',
         '-ar', '48000', '-ac', '2', '-f', 's16le', '-'], output / 'audio.s16')
    audio = (output / 'audio.s16').read_bytes()
    # AAC may pad its final 1024-sample block. Require continuous nonzero PCM
    # in every second, including the final complete second.
    count = len(audio) // 4
    if not seconds * 48000 <= count < seconds * 48000 + 1024:
        raise ValueError('audio duration differs from the video timeline')
    if any(not any(audio[i*192000:(i+1)*192000]) for i in range(seconds)):
        raise ValueError('audio contains an entire silent second')
    result = dict(schema=1, seconds=seconds, fps=60, width=1280, height=720,
                  media='video.mp4', sha256=hashlib.sha256(video.read_bytes()).hexdigest(),
                  bytes=video.stat().st_size, timeline=timeline, final_rgb=catalog['final_rgb'],
                  video_source_sha256=catalog['sha256'], audio_frames=count,
                  audio_sha256=hashlib.sha256(audio).hexdigest(),
                  tools={str(p):hashlib.sha256(p.read_bytes()).hexdigest() for p in (encoder,probe)})
    (output / 'manifest.json').write_text(json.dumps(result, indent=2)+'\n')
    (output / 'commands.json').write_text(json.dumps(commands, indent=2)+'\n')
    print(json.dumps(result))


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('output', type=Path)
    parser.add_argument('--encoder', type=Path, required=True)
    parser.add_argument('--probe', type=Path, required=True)
    parser.add_argument('--seconds', type=int, choices=(180, 300), default=180)
    args = parser.parse_args()
    prepare(args.output, args.encoder, args.probe, args.seconds)
