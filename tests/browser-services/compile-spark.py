#!/usr/bin/env python3
"""Isolated Spark x86 compile of actual native modules, never a guest run."""
import socket,subprocess,hashlib
from pathlib import Path
root=Path(__file__).resolve().parents[2]
assert socket.gethostname() in ('spark-a862','spark-acb5')
assert '/AluminOS-runs/browser-services-' in str(root)
evidence=root/'tests/browser-services/evidence';evidence.mkdir(exist_ok=True)
main=root/'kernel/src/main.rs'; manifest=root/'kernel/Cargo.toml'
original=main.read_text(); cargo=manifest.read_text()
workspace=root/'Cargo.toml'; workspace_original=workspace.read_text()
fixture='''
mod thread_runtime;
mod browser_owner;
mod browser_services;
// Compile real constructor and activation; never fabricate a device/Host/ID.
#[unsafe(no_mangle)]
pub unsafe fn browser_binding_construct(host:&'static acpi_host::BootstrapHost,
    scheduler:&'static browser_owner::NativeScheduler, owner:aluminos_scheduler::ThreadId,
    hooks:browser_owner::Hooks, inputs:browser_services::Inputs)->browser_owner::BrowserOwner {
    unsafe {browser_owner::BrowserOwner::new(host,scheduler,owner,hooks,inputs)}
}
'''
try:
    main.write_text(original+fixture)
    workspace.write_text(workspace_original.replace('exclude = [', 'exclude = ["personality/browser-runtime", "personality/browser-services", "services/http", ',1))
    manifest.write_text(cargo.replace('[features]', '[features]\nbrowser-binding-fixture = ["test-input", "dep:aluminos-network", "dep:aluminos-tls", "dep:aluminos-scheduler"]')+'''
aluminos-browser-runtime = {path = "../personality/browser-runtime"}
aluminos-browser-services = {path = "../personality/browser-services"}
aluminos-http = {path = "../services/http"}
rustls = {version = "=0.23.46", default-features = false}
''')
    p=subprocess.run([str(Path.home()/'.cargo/bin/cargo'),'+nightly-2026-10-26','rustc','-p','aluminos-kernel','--target','x86_64-unknown-none','--features','browser-binding-fixture','-j8','--','--emit=obj='+str(root/'target/browser-bindings.o'),'-C','codegen-units=1'],cwd=root,stdout=subprocess.PIPE,stderr=subprocess.STDOUT)
    (evidence/'x86-compile.log').write_bytes(p.stdout)
    print(p.stdout.decode()[-16000:]);assert p.returncode==0
finally:
    main.write_text(original);manifest.write_text(cargo);workspace.write_text(workspace_original)
(evidence/'fixture.rs.txt').write_text(fixture)
p=subprocess.run(['llvm-nm','--defined-only',str(root/'target/browser-bindings.o')],stdout=subprocess.PIPE,check=True)
names=[b'aluminos_browser_v1_request_start',b'aluminos_browser_v1_request_cancel',b'aluminos_browser_v1_present',b'browser_binding_construct']
assert all(n in p.stdout for n in names)
(evidence/'x86-symbols.log').write_bytes(b'\n'.join(l for l in p.stdout.splitlines() if b'browser' in l)+b'\n')
(evidence/'source.sha256').write_text(''.join(hashlib.sha256(p.read_bytes()).hexdigest()+'  '+str(p.relative_to(root))+'\n' for p in [root/'kernel/src/browser_owner.rs',root/'kernel/src/browser_services.rs',root/'personality/browser-services/src/lib.rs']))
