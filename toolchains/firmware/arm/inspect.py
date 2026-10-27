"""Run on Spark3 in retained run root after building and parsing CODE."""
from collections import Counter
import hashlib,json,pathlib,re,shutil,subprocess
r=pathlib.Path('source'); e=pathlib.Path('evidence')
before=json.loads((e/'patched-source-before.json').read_text()); after=json.loads((e/'patched-source-after.json').read_text())
changed=[p for p in before if before[p]!=after[p]]
assert changed==['ArmVirtPkg/ArmVirtQemuFvMain.fdf.inc']
unexpected=[p for p,h in after.items() if hashlib.sha256((r/p).read_bytes()).hexdigest()!=h]
assert not unexpected,unexpected
text=(e/'aavmf-no-net-ffs.txt').read_text(); old=(e/'official-ffs.txt').read_text()
names=lambda s:Counter(re.findall(r'^\s+Name: (.+)$',s,re.M))
a,b=names(old),names(text)
assert len(b)>100
guids=lambda s:Counter(g for g in re.findall(r'File \d+: ([0-9a-f-]{36})',s) if g!='ffffffff-ffff-ffff-ffff-ffffffffffff')
assert a-b==Counter({'VirtioNetDxe':1}) and not b-a
assert guids(old)-guids(text)==Counter({'a92cdb4b-82f1-4e0b-a516-8a655d371524':1}) and not guids(text)-guids(old)
assert 'a92cdb4b-82f1-4e0b-a516-8a655d371524' not in text.lower()
assert not any('virtioinput' in n.lower() or 'virtionet' in n.lower() for n in b)
assert {'Virtio10','VirtioPciDeviceDxe','VirtioBlkDxe','VirtioScsiDxe','VirtioRngDxe','VirtioSerialDxe','VirtioFsDxe','VirtioGpuDxe'}<=b.keys()
(e/'inventory-verification.json').write_text(json.dumps({'official_names':sum(a.values()),'variant_names':sum(b.values()),'removed_names':list((a-b).elements()),'added_names':list((b-a).elements()),'source_delta':changed,'unexpected_post_build_source_changes':unexpected,'virtio_modules':sorted(n for n in b if n.startswith('Virtio'))},indent=2)+'\n')
with (e/'tool-executables.sha256').open('w') as f:
 for n in ['gcc','aarch64-linux-gnu-gcc','aarch64-linux-gnu-ld','iasl','python3','make','patch','tar']:
  p=pathlib.Path(shutil.which(n)).resolve(); f.write(hashlib.sha256(p.read_bytes()).hexdigest()+'  '+str(p)+'\n')
# Retain binding and launch-relevant platform implementation, byte for byte.
for p in ['debian/rules','ArmVirtPkg/ArmVirtQemu.dsc','ArmVirtPkg/ArmVirtQemu.fdf','ArmVirtPkg/ArmVirtQemuFvMain.fdf.inc','OvmfPkg/Virtio10Dxe/Virtio10.c','OvmfPkg/Library/PlatformBootManagerLibLight/PlatformBm.c','OvmfPkg/VirtioBlkDxe/VirtioBlk.c','OvmfPkg/VirtioScsiDxe/VirtioScsi.c','OvmfPkg/VirtioRngDxe/VirtioRng.c','OvmfPkg/VirtioSerialDxe/VirtioSerial.c','OvmfPkg/VirtioFsDxe/DriverBinding.c','OvmfPkg/VirtioGpuDxe/DriverBinding.c']:
 dst=e/'source-excerpts'/p; dst.parent.mkdir(parents=True,exist_ok=True); shutil.copy2(r/p,dst)
