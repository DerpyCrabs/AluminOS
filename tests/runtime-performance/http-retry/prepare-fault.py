#!/usr/bin/env python3
"""Dedicated real-TLS fault fixture; never use for a performance result."""
import pathlib,sys,hashlib,json
src,out=map(pathlib.Path,sys.argv[1:3]);assert not out.exists()
s=src.read_text();anchor="        def do_GET(self):\n";assert s.count(anchor)==1
injection='''        def do_GET(self):
            # Test only: authenticated GET bytes arrived; close the real TLS/TCP
            # socket once before writing any response. No resource bytes change.
            close_once = False
            if self.path == '/speedometer/' and self.headers.get_all('Host') == ['aluminos.test']:
                with lock:
                    if not getattr(self.server, '_test_closed_once', False):
                        self.server._test_closed_once = True
                        close_once = True
            if close_once:
                record(dict(event='test-close-before-response', target=self.path))
                self.close_connection = True
                try:
                    self.connection.shutdown(socket.SHUT_RDWR)
                except OSError:
                    pass
                return
'''
s=s.replace(anchor,injection,1);out.write_text(s)
out.with_suffix('.provenance.json').write_text(json.dumps({'input_sha256':hashlib.sha256(src.read_bytes()).hexdigest(),'output_sha256':hashlib.sha256(out.read_bytes()).hexdigest(),'purpose':'one real TCP/TLS close before response; no benchmark-score acceptance'},indent=2)+'\n')
