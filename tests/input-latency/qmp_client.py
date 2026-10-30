"""Small synchronous QMP client; raw host transcript remains separate from traces."""
import json
import socket
import time

class QMP:
    def __init__(self, path, transcript):
        self.socket = socket.socket(socket.AF_UNIX)
        self.socket.settimeout(15)
        self.socket.connect(str(path))
        self.wire = self.socket.makefile('rwb', buffering=0)
        self.log = transcript.open('a')
        self.counter = 0
        assert 'QMP' in self.receive()
        self.command('qmp_capabilities')
    def record(self, direction, value):
        self.log.write(json.dumps({'host_ns':time.time_ns(),'direction':direction,'message':value})+'\n')
        self.log.flush()
    def receive(self):
        line = self.wire.readline(16*1024*1024)
        if not line.endswith(b'\n'):
            raise RuntimeError('truncated or oversized QMP record')
        value = json.loads(line)
        self.record('receive',value)
        return value
    def command(self, name, arguments=None):
        self.counter += 1
        ident=f'latency-{self.counter}'
        request={'execute':name,'arguments':arguments or {},'id':ident}
        self.record('send',request)
        self.wire.write((json.dumps(request)+'\n').encode())
        while True:
            response=self.receive()
            if response.get('id')==ident:
                if 'error' in response:
                    raise RuntimeError(response)
                return response['return']
    def close(self):
        self.wire.close();self.socket.close();self.log.close()
