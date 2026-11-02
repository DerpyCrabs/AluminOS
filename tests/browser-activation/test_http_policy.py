"""Compile the browser's actual HTTP policy hooks for app and fixture profiles."""
import json
import os
from pathlib import Path
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]

class BrowserHttpPolicy(unittest.TestCase):
    def test_actual_profile_hooks_select_absent_deadlines_for_all_apps(self):
        source = (ROOT / 'kernel/src/browser_services.rs').read_text()
        hooks = source[source.index('pub(crate) const fn limits()'):source.index('/// Authenticated inputs')]
        guest = (ROOT / 'kernel/src/browser_guest.rs').read_text()
        self.assertIn('let route = crate::browser_services::network_config(route);', guest)
        self.assertIn('limits:crate::browser_services::limits(),', guest)
        output = ROOT / 'target/browser-http-policy'
        output.mkdir(parents=True, exist_ok=True)
        directory = Path(tempfile.mkdtemp(prefix='run-', dir=output))
        (directory / 'main.rs').write_text('use aluminos_http::client::Limits;\n' + hooks + r'''
fn main() {
    let policy=limits();
    let config=network_config(aluminos_network::Config {address:[10,0,2,15],prefix_len:24,
        gateway:Some([10,0,2,2]),random_seed:1,connect_timeout_ms:30_000});
    assert_eq!(policy.timeout_ms,0);assert_eq!(policy.max_polls,0);
    assert_eq!(policy.max_body,usize::MAX);assert_eq!(config.connect_timeout_ms,0);
    let finite=Limits {timeout_ms:60_000,max_polls:1_200_000,max_body:1024};
    assert_eq!(finite.timeout_ms,60_000);assert_eq!(finite.max_polls,1_200_000);

}
''')
        manifest = directory / 'Cargo.toml'
        manifest.write_text('[package]\nname="browser-http-policy"\nversion="0.1.0"\nedition="2024"\n'
            + '[workspace]\n[[bin]]\nname="browser-http-policy"\npath="main.rs"\n'
            + '[features]\ntest-browser-local-desktop=[]\n[dependencies]\n'
            + 'aluminos-http={path=' + json.dumps(str(ROOT / 'services/http')) + '}\n'
            + 'aluminos-network={path=' + json.dumps(str(ROOT / 'services/network')) + '}\n')
        for name, features in [('fixture', []), ('local', ['--features', 'test-browser-local-desktop'])]:
            command = ['rustup','run','nightly-2026-10-26','cargo','run','--offline','-j2',
                '--manifest-path',str(manifest),'--target-dir',str(ROOT / 'target/host-fixtures')] + features
            (directory / (name+'-command.json')).write_text(json.dumps(command,indent=2)+'\n')
            result = subprocess.run(command,cwd=ROOT,env=dict(os.environ,CARGO_BUILD_JOBS='2'),capture_output=True,text=True,timeout=60)
            (directory / (name+'.log')).write_text(result.stdout+result.stderr)
            self.assertEqual(result.returncode,0,result.stderr[-4000:])

if __name__ == '__main__':
    unittest.main()
