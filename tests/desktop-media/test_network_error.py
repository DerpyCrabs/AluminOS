"""Execute the actual kernel classifier using genuine transport error enums."""
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile
import unittest

ROOT=Path(__file__).resolve().parents[2]

def function(text):
    anchor='pub(crate) fn error(e: &Error) -> u32 {'
    if text.count(anchor)!=1:raise ValueError('unique production classifier required')
    start=text.index(anchor);opening=text.index('{',start);depth=1;end=opening+1
    while depth:
        depth+=(text[end]=='{')-(text[end]=='}');end+=1
    return text[start:end]

class NetworkError(unittest.TestCase):
    def test_actual_classifier_and_existing_abi_categories(self):
        base=ROOT/'target/network-error-regression';base.mkdir(parents=True,exist_ok=True)
        out=Path(tempfile.mkdtemp(prefix='source-',dir=base));(out/'src').mkdir()
        source=ROOT/'kernel/src/browser_services.rs'
        header=ROOT/'personality/libc/browser/include/aluminos/browser-v1.h'
        native=ROOT/'personality/libc/browser/Requests/RequestClient.cpp'
        fixture=Path(__file__).with_name('fixtures')/'network-error.rs'
        names=('DNS','CONNECT','TIMEOUT','TLS','CERTIFICATE','CANCELLED','UNSUPPORTED','OTHER')
        values={}
        for name in names:
            matches=re.findall(r'\bALUMINOS_BROWSER_NETWORK_'+name+r'\s*=\s*(\d+)',header.read_text())
            self.assertEqual(len(matches),1,name);values[name]=int(matches[0])
        self.assertEqual((values['DNS'],values['CONNECT']),(1,2))
        text=native.read_text()
        self.assertRegex(text,r'case ALUMINOS_BROWSER_NETWORK_DNS:\s*return E::UnableToResolveHost;')
        self.assertRegex(text,r'case ALUMINOS_BROWSER_NETWORK_CONNECT:\s*return E::UnableToConnect;')
        (out/'src/classifier.rs').write_text(function(source.read_text())+'\n')
        (out/'src/lib.rs').write_text('\n'.join(f'const {name}:u32={value};'for name,value in values.items())+'\n'+fixture.read_text())
        deps={name:{'path':str(ROOT/path)}for name,path in [('aluminos-http','services/http'),('aluminos-network','services/network'),('aluminos-net','drivers/net'),('aluminos-tls','services/tls')]}
        manifest='[package]\nname="native-network-error-regression"\nversion="0.0.0"\nedition="2024"\n[workspace]\n[dependencies]\n'
        manifest+=''.join(name+'={path='+json.dumps(spec['path'])+'}\n'for name,spec in deps.items())
        manifest+='rustls={version="=0.23.46",default-features=false,features=["custom-provider"]}\n'
        (out/'Cargo.toml').write_text(manifest)
        cargo=os.environ.get('CARGO')or shutil.which('cargo')or str(Path.home()/'.cargo/bin/cargo')
        argv=[cargo,'+nightly-2026-10-26','test','--offline','--manifest-path',str(out/'Cargo.toml'),'-j','2','--','--test-threads=1']
        (out/'command.json').write_text(json.dumps(argv)+'\n')
        env=dict(os.environ,CARGO_TARGET_DIR=str(out/'target'))
        pins={str(p):hashlib.sha256(p.read_bytes()).hexdigest()for p in [source,header,native,fixture,Path(__file__),ROOT/'services/http/src/client.rs',ROOT/'services/network/src/lib.rs',ROOT/'services/tls/src/lib.rs']}
        with(out/'run.log').open('xb')as log:result=subprocess.run(argv,cwd=out,env=env,stdout=log,stderr=subprocess.STDOUT,timeout=180)
        (out/'result.json').write_text(json.dumps(dict(exit=result.returncode,files=pins,abi=values),sort_keys=True,indent=2)+'\n')
        self.assertEqual(result.returncode,0,str(out)+'\n'+(out/'run.log').read_text()[-5000:])

if __name__=='__main__':unittest.main()
