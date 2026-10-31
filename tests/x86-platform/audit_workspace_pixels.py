"""Replay the x86 glyph predicate and mutations against retained real palettes."""
import argparse
import hashlib
import json
from pathlib import Path
import workspace_pixels

PALETTES={
 'caffeine-dark':((41,37,36),(245,240,235),(28,25,23)),
 'caffeine-light':((250,250,249),(26,24,22),(245,244,242)),
 'cosmic-light':((250,250,255),(37,37,72),(240,239,248)),
 'cosmic-dark':((37,37,64),(232,232,248),(26,26,42)),
 'default-dark':((40,40,40),(248,248,248),(24,24,24)),
 'default-light':((255,255,255),(18,18,18),(248,247,244)),
}

def check(path,name):
    raw=path.read_bytes();parts=raw.split(b'\n',3)
    if parts[:3]!=[b'P6',b'1024 768',b'255'] or len(parts[3])!=1024*768*3:
        raise ValueError('closed 1024x768 P6 capture required')
    frame=(1024,768,bytearray(parts[3]));panel,ink,bg=PALETTES[name]
    result={'path':str(path),'sha256':hashlib.sha256(raw).hexdigest()}
    if tuple(frame[2][3000:3003])!=panel:
        return dict(result,disposition='preceding palette during polling')
    positive=workspace_pixels.launcher_text(frame,ink,bg)
    negatives={}
    for mutation in ('blank','old-ink','wrong-background','low-coverage','wrong-hue'):
        changed=(1024,768,bytearray(frame[2]))
        for y in range(386,410):
            for x in range(50,275):
                offset=(y*1024+x)*3;value=tuple(frame[2][offset:offset+3])
                if mutation=='wrong-background':
                    replacement=tuple((v+32)%256 for v in bg) if value==bg else value
                elif value==bg:continue
                elif mutation=='blank':replacement=bg
                elif mutation=='old-ink':replacement=(26,24,22) if sum(ink)>sum(bg) else (245,240,235)
                elif mutation=='low-coverage':replacement=tuple(round(b+.3*(f-b)) for f,b in zip(ink,bg))
                else:replacement=(255,0,255)
                changed[2][offset:offset+3]=bytes(replacement)
        negatives[mutation]=not workspace_pixels.launcher_text(changed,ink,bg)
    return dict(result,disposition='actual expected panel',positive=positive,negatives=negatives)


def main():
    parser=argparse.ArgumentParser(description=__doc__);parser.add_argument('runs',type=Path,nargs='+');args=parser.parse_args()
    records=[];palettes=set()
    for run in args.runs:
        for name in PALETTES:
            for path in sorted(run.glob(name+'-[0-9]*.ppm')):
                record=check(path,name);records.append(record)
                if record.get('positive'):palettes.add(name)
    output={'predicate_sha256':hashlib.sha256(Path(workspace_pixels.__file__).read_bytes()).hexdigest(),
            'palettes':sorted(palettes),'captures':records}
    print(json.dumps(output,indent=2))
    assert palettes==set(PALETTES),'all six retained palettes required'
    actual=[record for record in records if 'positive' in record]
    assert actual and all(record['positive'] and all(record['negatives'].values()) for record in actual)

if __name__=='__main__':main()
