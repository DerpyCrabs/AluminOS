#!/usr/bin/env python3
"""Transform a fresh remote diagnostic checkout; never an accepted source tree."""
import argparse,hashlib,json,os,pathlib
p=argparse.ArgumentParser(description=__doc__);p.add_argument('root',type=pathlib.Path);a=p.parse_args()
root=a.root.resolve();assert 'AluminOS-runs' in root.parts and root.name.startswith('run.')
assert not (root/'diagnostic-idle-profile.json').exists()
changes={}
def transform(name, replacements):
 path=root/name;before=path.read_bytes();text=before.decode()
 for old,new in replacements:
  assert text.count(old)==1,(name,old)
  text=text.replace(old,new,1)
 temp=path.with_name(path.name+'.idle-profile-new');assert not temp.exists();temp.write_text(text);os.replace(temp,path)
 changes[name]={'before_sha256':hashlib.sha256(before).hexdigest(),'after_sha256':hashlib.sha256(path.read_bytes()).hexdigest()}
transform('kernel/src/acpi_host.rs',[(f'        fn {name}',f'        #[inline(always)]\n        fn {name}') for name in ['with<R>(&self, f: impl FnOnce(&mut State) -> R) -> R','delay(&self, ns: u64, progress: bool)','now_ns(&self) -> u64','stall_us(&self, us: u8)']])
transform('arch/aarch64/runtime.rs', [('        pub fn now_ns(', '        #[inline(always)]\n        pub fn now_ns(')])
time_edits=[('    fn now_ns(', '    #[inline(always)]\n    fn now_ns('), ('    pub fn now_ticks(', '    #[inline(always)]\n    pub fn now_ticks(')]
# New immutable counter capability must also stay inside the idle symbol.
if 'impl CounterReader {' in (root/'arch/aarch64/time.rs').read_text():
 time_edits += [('    pub fn now_ns(', '    #[inline(always)]\n    pub fn now_ns('), ('#[inline]\nfn read_counter(', '#[inline(always)]\nfn read_counter(')]
transform('arch/aarch64/time.rs',time_edits)
transform('kernel/platform/src/tick_scale.rs', [('    pub fn ticks_to_ns(', '    #[inline(always)]\n    pub fn ticks_to_ns('), ('#[inline]\nfn scale(', '#[inline(always)]\nfn scale(')])
transform('kernel/src/browser_guest.rs',[
 ('{host.stall_us(50);}','{profile_idle_wait(host);}'),
])
# Insert before the existing cfg attribute, keeping that attribute on its function.
path=root/'kernel/src/browser_guest.rs';s=path.read_text();needle='#[cfg(feature="test-browser-google")]\npub(crate) fn mapping_metric';assert s.count(needle)==1
s=s.replace(needle,'''// Diagnostic-only attribution boundary. Its clock/loop are inlined here so
// sampled idle cycles do not share the active clock-reader symbol.
#[inline(never)]
fn profile_idle_wait(host: &BootstrapHost) { host.stall_us(50); }

'''+needle)
path.write_text(s);changes['kernel/src/browser_guest.rs']['after_sha256']=hashlib.sha256(path.read_bytes()).hexdigest()
(root/'diagnostic-idle-profile.json').write_text(json.dumps({'diagnostic_only':True,'changes':changes,'semantics':'Same50us idle wait, hardware clock, dispatch and deadlines. Attribution/codegen changes invalidate unprofiled-score comparison. Active-task samples are not claimed to be exclusively scored benchmark work.'},indent=2)+'\n')
