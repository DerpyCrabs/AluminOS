"""Execute production desktop refresh admission from a nested owner event loop."""
import os
from pathlib import Path
import subprocess
import tempfile
import unittest
ROOT=Path(__file__).resolve().parents[2]

def function(text,anchor):
    start=text.index(anchor);end=text.index('{',start)+1;depth=1
    while depth:
        depth+=(text[end]=='{')-(text[end]=='}');end+=1
    return text[start:end]

class ShellRefresh(unittest.TestCase):
    def test_refresh_reentry_busy_retry_and_revision_deduplication(self):
        text=(ROOT/'personality/browser-shell/NativeBridge.cpp').read_text()
        tick=function(text,'extern "C" void aluminos_shell_v1_tick(')
        refresh=function(text,'void refresh_desktop()')
        driver=r'''
#include <cassert>
#include <cstdint>
using u64=uint64_t;
#define VERIFY(x) assert(x)
template<class F>struct ScopeGuard {F f;ScopeGuard(F value):f(value){}~ScopeGuard(){f();}};
static u64 desktop_view=0,last_revision=0,metadata_revision=1,requested_revision=1,last_viewport_revision=0,viewport_revision=1;
static bool refreshing_desktop=false,decorations_ready=true,root_capture_pending=false;
static int notifications=0,resize_status=0,resizes=0;
constexpr int ALUMINOS_INTERACTION_BUSY=7;
struct ShellSnapshot {unsigned output_width=1920,output_height=1280;u64 viewport_revision=1;};
ShellSnapshot aluminos_shell_snapshot_v1(){return {1920,1280,viewport_revision};}
void refresh_metadata(ShellSnapshot const&){metadata_revision=requested_revision;}
bool sync_decoration_surfaces(ShellSnapshot const&){return decorations_ready;}
void poll_menus(){}void poll_browser_stops(){}
namespace AluminOSShell {void report_notification_counts(){}void refresh_desktop();}
int aluminos_shell_v1_resize(u64 view,unsigned,unsigned){assert(view==19);++resizes;return resize_status;}
void aluminos_shell_v1_notify(u64 view){
    assert(view==19);++notifications;
    // A nested owner loop can receive another render pulse during notification.
    AluminOSShell::refresh_desktop();
}
'''+tick+'\nnamespace AluminOSShell {\n'+refresh+r'''
}
int main(){
    AluminOSShell::refresh_desktop();assert(!notifications);
    desktop_view=19;decorations_ready=false;
    AluminOSShell::refresh_desktop();assert(!notifications&&!refreshing_desktop&&!last_revision);
    decorations_ready=true;resize_status=ALUMINOS_INTERACTION_BUSY;
    AluminOSShell::refresh_desktop();assert(!notifications&&!refreshing_desktop&&!last_revision);
    resize_status=0;
    AluminOSShell::refresh_desktop();assert(notifications==1&&!refreshing_desktop&&last_revision==1);
    auto initial_resizes=resizes;
    AluminOSShell::refresh_desktop();assert(notifications==1);
    requested_revision=3459;
    AluminOSShell::refresh_desktop();assert(notifications==2&&!refreshing_desktop&&last_revision==3459);
    assert(resizes==initial_resizes); // Metadata/motion must not reconfigure the raster.
    ++requested_revision;++viewport_revision;resize_status=ALUMINOS_INTERACTION_BUSY;
    AluminOSShell::refresh_desktop();assert(notifications==2&&last_viewport_revision==1);
    resize_status=0;
    AluminOSShell::refresh_desktop();assert(notifications==3&&last_viewport_revision==2);
    assert(resizes==initial_resizes+2); // Retry the output configure before notifying DOM.
    // A DOM region commit can arrive without a new native model revision.
    // Retain it in a fresh capture, retrying queue backpressure independently.
    root_capture_pending=true;resize_status=ALUMINOS_INTERACTION_BUSY;
    AluminOSShell::refresh_desktop();assert(root_capture_pending&&notifications==3);
    resize_status=0;
    AluminOSShell::refresh_desktop();assert(!root_capture_pending&&notifications==3);
    auto captured=resizes;
    AluminOSShell::refresh_desktop();assert(resizes==captured);
}
'''
        parent=ROOT/'target/shell-refresh-tests';parent.mkdir(parents=True,exist_ok=True)
        out=Path(tempfile.mkdtemp(dir=parent));(out/'main.cpp').write_text(driver)
        with (out/'build.log').open('w') as log:
            subprocess.run([os.environ.get('CXX','c++'),'-std=c++20','-O2','-Wall','-Wextra','-Werror',str(out/'main.cpp'),'-o',str(out/'test')],stdout=log,stderr=subprocess.STDOUT,check=True)
        subprocess.run([str(out/'test')],check=True)

if __name__=='__main__':unittest.main()
