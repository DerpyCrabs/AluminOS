#!/usr/bin/env python3
"""Exercise the production root-region admission across movement and resize."""
from pathlib import Path
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]


class ShellViewport(unittest.TestCase):
    def test_root_regions_follow_viewport_not_window_revision(self):
        source = (ROOT / 'kernel/src/browser_owner.rs').read_text()
        start = source.index('        let frame=self.state(|s| {')
        end = source.index('\n        });', start)
        body = source[start:end].split('|s| {', 1)[1]
        fixture = r'''
#[derive(Default)]
struct Desktop { regions: Vec<u64> }
impl Desktop {
    fn set_shell_interactive_regions(&mut self, regions: Vec<u64>)->Result<(),()> {
        self.regions=regions; Ok(())
    }
    fn capture_shell_frame(&self)->Result<Vec<u64>,()> {Ok(self.regions.clone())}
}
struct State {shell_revision:u64,shell_viewport_revision:u64,desktop:Desktop}
fn submit(s:&mut State,revision:u64,regions:Vec<u64>)->Option<Vec<u64>> {
BODY
}
fn main() {
    let mut state=State{shell_revision:10,shell_viewport_revision:1,desktop:Desktop::default()};
    assert_eq!(submit(&mut state,1,vec![100]),Some(vec![100]));
    // Motion/focus/model changes preserve the captured root coordinate space.
    state.shell_revision+=1;
    assert_eq!(submit(&mut state,1,vec![101]),Some(vec![101]));
    // Output reconfiguration rejects stale DOM regions before mutating input.
    state.shell_viewport_revision+=1;
    assert_eq!(submit(&mut state,1,vec![999]),None);
    assert_eq!(state.desktop.regions,vec![101]);
    assert_eq!(submit(&mut state,2,vec![102]),Some(vec![102]));
}
'''.replace('BODY', body)
        with tempfile.TemporaryDirectory(prefix='aluminos-shell-viewport-') as directory:
            path = Path(directory)
            (path / 'test.rs').write_text(fixture)
            subprocess.run(['rustc', '--edition=2024', str(path / 'test.rs'), '-o', str(path / 'test')], check=True)
            subprocess.run([str(path / 'test')], check=True)


if __name__ == '__main__':
    unittest.main()
