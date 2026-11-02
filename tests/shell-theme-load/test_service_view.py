"""Execute the real page initialization against eager backing-store allocation."""
from pathlib import Path
import os
import subprocess
import tempfile
import unittest
ROOT = Path(__file__).resolve().parents[2]

class ServiceView(unittest.TestCase):
    def test_service_has_no_raster_viewport_or_render_clock(self):
        source = (ROOT/'personality/browser-shell/ShellView.cpp').read_text()
        start = source.index('Web::WebIDL::ExceptionOr<void> ShellView::initialize_page(')
        end = source.index('void ShellView::visit_edges(', start)
        actual = source[start:end]
        parent = ROOT/'target/service-view-tests'
        parent.mkdir(parents=True, exist_ok=True)
        output = Path(tempfile.mkdtemp(prefix='run-', dir=parent))
        negative = actual.replace('if (m_displayed) {', 'if (true) {')
        self.assertNotEqual(actual, negative)
        for name, body, passes in [('production', actual, True), ('hidden-viewport', negative, False)]:
            run = output/name
            run.mkdir()
            (run/'service-view.inc').write_text(body)
            binary = run/'test'
            with (run/'build.log').open('w') as log:
                subprocess.run([os.environ.get('CXX', 'c++'), '-std=c++20', '-Wall', '-Wextra', '-Werror', '-I'+str(run), str(ROOT/'tests/shell-theme-load/fixtures/service-view.cpp'), '-o', str(binary)], stdout=log, stderr=subprocess.STDOUT, check=True)
            result = subprocess.run([str(binary)])
            self.assertEqual(result.returncode == 0, passes)
        print('Service viewport evidence:', output)

if __name__ == '__main__': unittest.main()
