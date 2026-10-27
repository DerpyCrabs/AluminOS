"""Read-only inspection plus rejection of a corrupt bridge, on Spark3."""
import importlib.util,json,pathlib,stat,tempfile
root=pathlib.Path('/home/crab/Projects/AluminOS-cxx-arm-activation')
script=root/'repo/toolchains/cxx/arm-activation/browser-inputs.py'
spec=importlib.util.spec_from_file_location('arm_inputs',script); module=importlib.util.module_from_spec(spec); spec.loader.exec_module(module)
frozen=root/'freeze-check/browser-inputs'; manifest=json.loads((frozen/'inputs-manifest.json').read_text())
assert len(manifest)==78
assert sum(r['kind']=='archive' for r in manifest)==76
links=(frozen/'link-inputs.txt').read_text().splitlines()
assert len(links)==len(set(links))==77
assert links==[r['name'] for r in manifest if r['kind']!='resources']
assert stat.S_IMODE(frozen.stat().st_mode)==0o555
for r in manifest:
 p=frozen/r['name']; assert module.digest(p)==r['sha256']; assert stat.S_IMODE(p.stat().st_mode)==0o444
with tempfile.TemporaryDirectory(dir=root) as temporary:
 t=pathlib.Path(temporary); bridge=t/'bad-bridge.o'; bridge.write_bytes(b'corrupt')
 try: module.freeze(t/'rejected',bridge=bridge)
 except ValueError as error:
  assert 'input SHA256 mismatch' in str(error)
 else: raise AssertionError('corrupt bridge accepted')
 assert not (t/'rejected').exists()
print(json.dumps(dict(archive_count=76,link_count=77,resource_count=1,files_readonly=True,directory_readonly=True,all_copied_hashes_match=True,corrupt_bridge_rejected_before_copy=True),indent=2))
