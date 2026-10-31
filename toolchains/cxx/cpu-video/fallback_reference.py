#!/usr/bin/env python3
"""Independent host decode/reference for this exact unspecified-CICP clip.

The pinned GPU source defaults to limited BT.709 and a2.4 display gamma;
FFmpeg's ordinary RGB export uses different defaults. This is a reference
generator, never linked into a guest. It changes neither decoder nor tolerance.
"""
import argparse
import functools
import hashlib
import json
from pathlib import Path
import subprocess

FIXTURE='0e5a356f5733e44c174f48dd2cf3ef0480dd005058cdfae569841e2fdf5518b9'
SOURCES={
 'ladybird/Libraries/LibMedia/Color/CodingIndependentCodePoints.h':'22b2a5f00b747ddc8591a92c79e7d090c782503c0f92cff69ece80516f01f997',
 'ladybird/Libraries/LibMedia/FFmpeg/FFmpegVideoDecoder.cpp':'5a453ff68c4ce2ce4374948fac1ed356f366aae3f543222434e1d8d8445c7766',
 'ladybird/Libraries/LibGfx/YUVData.cpp':'5faf424274757405dbe52f9bd2d0bc578187f8c76de7973c7a291afd755133b1',
 'ladybird/Libraries/LibGfx/ImmutableBitmap.cpp':'d9c5055df97e76b5dad302db4064928f2e14d1248ee8f9652f0f9ce11a001740',
 'skia/include/core/SkColorSpace.h':'7be0bf06dfd49fb10ae496ead87b5494b536f796ba7ff2103787f0dc7835ca56',
}

def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()

def quantize(value):
    return int(max(0,min(1,value))*255+0.5)

def display_to_srgb(code):
    linear=(code/255)**2.4
    return quantize(12.92*linear if linear<=0.0031308 else 1.055*linear**(1/2.4)-0.055)

GAMMA=tuple(display_to_srgb(code) for code in range(256))

@functools.lru_cache(maxsize=65536)
def rgb(y,u,v):
    # Derive limited-range BT.709 from its luma weights, independently of
    # Skia's matrix object and the production helper.
    kr,kb=0.2126,0.0722;kg=1-kr-kb
    yy=(y-16)/219;cb=(u-128)/224;cr=(v-128)/224
    red=yy+2*(1-kr)*cr
    blue=yy+2*(1-kb)*cb
    green=yy-2*kb*(1-kb)/kg*cb-2*kr*(1-kr)/kg*cr
    return bytes(GAMMA[quantize(channel)] for channel in (red,green,blue))

def centred(plane,width,height,x,y):
    # Centre-sited420 reconstruction, with edge replication.
    xx=max(0,min(width-1,(x+0.5)/2-0.5))
    yy=max(0,min(height-1,(y+0.5)/2-0.5))
    left,top=int(xx),int(yy);right=min(left+1,width-1);bottom=min(top+1,height-1)
    fx,fy=xx-left,yy-top
    upper=plane[top*width+left]*(1-fx)+plane[top*width+right]*fx
    lower=plane[bottom*width+left]*(1-fx)+plane[bottom*width+right]*fx
    return upper*(1-fy)+lower*fy

def render_frame(data,width,height):
    assert width>0 and height>0
    cw,ch=(width+1)//2,(height+1)//2
    size=width*height;chroma=cw*ch
    assert len(data)==size+2*chroma
    yy,uu,vv=data[:size],data[size:size+chroma],data[size+chroma:]
    return b''.join(rgb(yy[y*width+x],centred(uu,cw,ch,x,y),centred(vv,cw,ch,x,y))
                    for y in range(height) for x in range(width))

def main():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument('sdk',type=Path);parser.add_argument('host_tools',type=Path)
    parser.add_argument('input',type=Path);parser.add_argument('output',type=Path)
    args=parser.parse_args()
    source=args.sdk.resolve(strict=True)/'work/native-source'
    for name,digest in SOURCES.items():assert sha(source/name)==digest,name
    tools=args.host_tools.resolve(strict=True)/'usr/bin'
    ffmpeg,ffprobe=tools/'ffmpeg',tools/'ffprobe'
    assert sha(ffmpeg)=='dbb8cc21c4b4e0e9bbb750cf74f7af6b023199e1b311eb2f6aec31c9722ceb88'
    assert sha(ffprobe)=='94aeaba8eb9cd72e48310674718fef2a71d0c57c1f592612e90e252c515d9d6c'
    clip=args.input.resolve(strict=True);assert sha(clip)==FIXTURE
    output=args.output.resolve();assert not output.exists()
    assert not any(output.is_relative_to(path.resolve()) for path in (args.sdk,args.host_tools,clip.parent))
    output.mkdir(parents=True)
    probe=[str(ffprobe),'-v','error','-show_entries','stream=index,codec_name,width,height,pix_fmt,color_range,color_space,color_transfer,color_primaries','-of','json',str(clip)]
    metadata=json.loads(subprocess.check_output(probe))
    video=next(row for row in metadata['streams'] if row['index']==0)
    assert (video['codec_name'],video['width'],video['height'],video['pix_fmt'])==('h264',320,180,'yuv420p')
    assert all(video.get(key) in (None,'unknown','unspecified') for key in
               ('color_range','color_space','color_transfer','color_primaries'))
    command=[str(ffmpeg),'-nostdin','-hide_banner','-n','-threads','1','-i',str(clip),'-map','0:v:0','-pix_fmt','yuv420p','-f','rawvideo',str(output/'decoded.yuv')]
    report=dict(input_sha256=FIXTURE,source_policy=SOURCES,probe=probe,decode=command,metadata=metadata,
                generator_sha256=sha(Path(__file__)),
                policy='pinned unspecified CICP: BT709 limited, Rec709 primaries, BT1886 display gamma2.4 -> sRGB',
                production_code_used=False,accepted=False)
    (output/'reference.json').write_text(json.dumps(report,indent=2)+'\n')
    with (output/'decode.log').open('w') as log:subprocess.run(command,stdout=log,stderr=subprocess.STDOUT,check=True)
    raw=(output/'decoded.yuv').read_bytes();frame_size=320*180*3//2
    assert len(raw)==frame_size*32
    with (output/'reference.rgb').open('xb') as destination:
        for index in range(32):destination.write(render_frame(raw[index*frame_size:(index+1)*frame_size],320,180))
    assert sha(clip)==FIXTURE
    for name,digest in SOURCES.items():assert sha(source/name)==digest,name
    report.update(raw_yuv_sha256=sha(output/'decoded.yuv'),reference_sha256=sha(output/'reference.rgb'),frames=32)
    (output/'reference.json').write_text(json.dumps(report,indent=2)+'\n')
    print(report['reference_sha256'])

if __name__=='__main__':main()
