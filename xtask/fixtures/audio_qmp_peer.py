"""Deterministic protocol peer; never real guest or media evidence."""
import json,socket,sys
from pathlib import Path
mode,serial=sys.argv[1:3]
address=sys.argv[sys.argv.index('-qmp')+1].removeprefix('unix:').split(',')[0]
with socket.socket(socket.AF_UNIX) as peer:
    peer.connect(address);reader=peer.makefile('rb')
    def send(value):peer.sendall(json.dumps(value).encode()+b'\n')
    send({'QMP':{}})
    assert json.loads(reader.readline())['execute']=='qmp_capabilities'
    send({'return':{},'id':'caps'})
    assert json.loads(reader.readline())['execute']=='cont'
    send({'return':{},'id':'start'})
    evidence='AluminOS: browser-native AUDIO-CONSUMER owner-guard engine=denied\nAluminOS: browser-native AUDIO-CONSUMER retired stale=denied tokens=nonreused\nAluminOS: browser-native AUDIO-CONSUMER begin worker=20\nAluminOS: browser-native AUDIO-CONSUMER end frames=24480 completed=24480 nonzero=47920\n'
    completed=mode!='stale'
    Path(serial).write_text(evidence if completed else '')
    clicked=False;captures=0
    while line:=reader.readline():
        command=json.loads(line)
        if command['execute']=='input-send-event':
            assert not clicked;clicked=True
            completed=True;Path(serial).write_text(evidence)
        elif command['execute']=='screendump':
            pixels=bytearray(bytes((24,35,45))*(1024*768))
            if completed:captures+=1
            ended=(mode=='delayed' and captures>=3) or (mode=='stale' and not completed) or (mode=='regressed' and captures==1)
            color=bytes((32,160,96) if ended else (32,96,224))
            for y in range(380,404):
                pixels[(y*1024+84)*3:(y*1024+172)*3]=color*88
            Path(command['arguments']['filename']).write_bytes(b'P6\n1024 768\n255\n'+pixels)
        elif command['execute']=='quit':
            assert mode=='delayed' and captures>=4,'quit before independently checked final Ended capture'
            send({'event':'SHUTDOWN','data':{'reason':'host-qmp-quit','guest':False}})
            send({'return':{},'id':command['id']});break
        else:raise AssertionError(command)
        send({'return':{},'id':command['id']})
