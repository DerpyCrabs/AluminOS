"""Execute configure completion against primary and application navigables."""
import os
from pathlib import Path
import subprocess
import tempfile
import unittest

ROOT=Path(__file__).resolve().parents[2]

class Configure(unittest.TestCase):
    def test_unchanged_extent_records_new_capture_for_only_the_target_view(self):
        source=(ROOT/'personality/browser-shell/Embedding.cpp').read_text()
        start=source.index('extern "C" void aluminos_shell_v1_configure_ready(')
        end=source.index('extern "C" uint32_t aluminos_shell_v1_interaction_focus',start)
        production=source[start:end]
        fixture=r'''
#include <cassert>
#include <cstdint>
#include <vector>
void aluminos_browser_v1_assert_owner_thread() {}
struct Client { uint64_t value; uint64_t id() const {return value;} };
struct Page { Client value; Client& client() {return value;} };
struct Navigable {
    Page value; unsigned recordings=0;
    Page& page() {return value;}
    void set_needs_repaint() {++recordings;}
};
namespace Web::HTML {
std::vector<Navigable*> navigables;
auto& all_navigables() {return navigables;}
struct Loop { unsigned queued=0; void queue_task_to_update_the_rendering() {++queued;} } loop;
auto& main_thread_event_loop() {return loop;}
}
PRODUCTION
int main() {
    Navigable primary{{{1}}},app{{{3}}},nested{{{3}}},peer{{{4}}};
    Web::HTML::navigables={&primary,&app,&nested,&peer};
    // No size changes: this is the configure generation barrier itself.
    aluminos_shell_v1_configure_ready(1);
    assert(primary.recordings==1 && !app.recordings && !peer.recordings);
    aluminos_shell_v1_configure_ready(3);
    aluminos_shell_v1_configure_ready(3);
    assert(primary.recordings==1 && app.recordings==2 && nested.recordings==2 && !peer.recordings);
    assert(Web::HTML::loop.queued==3);
}
'''
        parent=ROOT/'target/configure-tests';parent.mkdir(parents=True,exist_ok=True)
        output=Path(tempfile.mkdtemp(prefix='run-',dir=parent))
        for name,code,passes in [('production',production,True),('missing-recording',production.replace('navigable->set_needs_repaint();','(void)navigable;'),False)]:
            case=output/name;case.mkdir();(case/'test.cpp').write_text(fixture.replace('PRODUCTION',code))
            with (case/'build.log').open('w') as log:
                subprocess.run([os.environ.get('CXX','c++'),'-std=c++20','-O2','-Wall','-Wextra','-Werror',str(case/'test.cpp'),'-o',str(case/'test')],stdout=log,stderr=subprocess.STDOUT,check=True)
            with (case/'run.log').open('w') as log:
                result=subprocess.run([str(case/'test')],cwd=case,stdout=log,stderr=subprocess.STDOUT)
            self.assertEqual(result.returncode==0,passes)

if __name__=='__main__':unittest.main()
