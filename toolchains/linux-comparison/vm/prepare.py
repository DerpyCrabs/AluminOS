#!/usr/bin/env python3
"""Spark3-only isolated Ubuntu ARM VM preparation; never installs host packages."""
import hashlib,json,os,pathlib,platform,shutil,subprocess,sys
ROOT=pathlib.Path('/home/crab/Projects/AluminOS-linux-comparison')
URL='https://cloud-images.ubuntu.com/noble/20261017/'
IMAGE='noble-server-cloudimg-arm64.img'
PREVIOUS=pathlib.Path('/home/crab/Projects/AluminOS-runs/run.vyFjD4ys/target/xtask/logs/run-1793106290699180695-1358240')
RUN=PREVIOUS/'aarch64-browser-speedometer-1793106321346727133-1358240'
QEMU=pathlib.Path('/home/crab/qemu-arm-net/build/qemu-system-aarch64')
SLIRP=pathlib.Path('/home/crab/qemu-arm-net/sysroot/usr/lib/aarch64-linux-gnu/libslirp.so.0.4.0')
PINS={'CODE.fd':('edc5918cad7caa122afc3d35867a4ffd4b2dcd7f44a6122433315bfa17dbd943',RUN/'CODE.fd'),
 'VARS.pristine.fd':('b3b855c5a80310168051164986855692d1bdb06e67619856177965cd87c6774f',PREVIOUS/'source/toolchains/firmware/arm/evidence/artifacts/AAVMF_VARS.no-net.fd'),
 'vgabios-ramfb.bin':('547afbe25102dd113e6c6c20a84d135e252ad2ba0d35521c097abbe16b85c29a',RUN/'qemu-roms/vgabios-ramfb.bin')}
def sha(p):
 with p.open('rb') as f:return hashlib.file_digest(f,'sha256').hexdigest()
def run(args,log):
 p=subprocess.run([str(a) for a in args],stdout=subprocess.PIPE,stderr=subprocess.STDOUT,text=True)
 log.write_text(p.stdout)
 if p.returncode:raise RuntimeError(f'command failed ({p.returncode}); see {log}')
 return p.stdout
assert platform.machine()=='aarch64' and pathlib.Path('/dev/kvm').exists()
os.umask(0o077)
resume=sys.argv[1:]==['--resume-download']
if resume:
 assert ROOT.exists() and not (ROOT/'run/root.qcow2').exists() and not (ROOT/'private/id_ed25519').exists()
else:
 ROOT.mkdir() # Never reuse an existing comparison.
for d in ['base','firmware','roms','private','seed','run','evidence']:(ROOT/d).mkdir(exist_ok=resume)
e=ROOT/'evidence'
for name in ['index.html','SHA256SUMS','SHA256SUMS.gpg',IMAGE,'noble-server-cloudimg-arm64.manifest']:
 target=ROOT/'base'/name
 if resume and name!=IMAGE and target.exists() and target.stat().st_size:continue
 run(['curl','--fail','--location','--silent','--show-error','--retry','2','--continue-at','-','--max-time','1800','--output',target,URL+('' if name=='index.html' else name)],e/(name+'.download.log'))
run(['gpgv','--status-fd','1','--keyring','/usr/share/keyrings/ubuntu-cloudimage-keyring.gpg',ROOT/'base/SHA256SUMS.gpg',ROOT/'base/SHA256SUMS'],e/'signature.log')
entries={line.split()[1].lstrip('*'):line.split()[0] for line in (ROOT/'base/SHA256SUMS').read_text().splitlines()}
assert sha(ROOT/'base'/IMAGE)==entries[IMAGE], 'authenticated image hash mismatch'
assert sha(ROOT/'base/noble-server-cloudimg-arm64.manifest')==entries['noble-server-cloudimg-arm64.manifest'], 'authenticated package manifest mismatch'
for name,(pin,source) in PINS.items():
 assert sha(source)==pin,(name,'source mismatch')
 target=ROOT/('roms' if name.endswith('.bin') else 'firmware')/name
 shutil.copyfile(source,target);target.chmod(0o444)
assert sha(QEMU)=='0b9c361c274b92b8ae3f4183900e7c9cc3a73150415be057bfad57abd1f7e446'
assert sha(SLIRP)=='8323b74b15d0636350d559cdbf38ad9b8460f20580c1a45e9cad02ffe1164e0e'
for p in (ROOT/'base').iterdir():p.chmod(0o444)
info=json.loads(run(['qemu-img','info','--output=json',ROOT/'base'/IMAGE],e/'base-info.json'))
assert info['format']=='qcow2'
run(['qemu-img','create','-f','qcow2','-F','qcow2','-b',ROOT/'base'/IMAGE,ROOT/'run/root.qcow2'],e/'overlay-create.log')
run(['qemu-img','resize',ROOT/'run/root.qcow2','64G'],e/'overlay-resize.log')
shutil.copyfile(ROOT/'firmware/VARS.pristine.fd',ROOT/'run/VARS.fd')
run(['ssh-keygen','-q','-t','ed25519','-N','','-C','aluminos-linux-comparison','-f',ROOT/'private/id_ed25519'],e/'key-generation.log')
(ROOT/'private/id_ed25519').chmod(0o600)
public=(ROOT/'private/id_ed25519.pub').read_text().strip()
assert public.startswith('ssh-ed25519 ') and '\n' not in public
(ROOT/'seed/user-data').write_text('''#cloud-config
users:
  - name: aluminos
    gecos: AluminOS Linux comparison
    groups: [sudo]
    shell: /bin/bash
    sudo: ALL=(ALL) NOPASSWD:ALL
    lock_passwd: true
    ssh_authorized_keys:
      - '''+public+'''
ssh_pwauth: false
disable_root: true
package_update: false
package_upgrade: false
''')
(ROOT/'seed/meta-data').write_text('instance-id: aluminos-linux-comparison-20261017\nlocal-hostname: aluminos-linux-comparison\n')
(ROOT/'seed/network-config').write_text('''version: 2
ethernets:
  comparison:
    match:
      macaddress: "52:54:00:12:34:56"
    set-name: eth0
    dhcp4: true
    dhcp6: false
''')
run(['xorriso','-as','mkisofs','-quiet','-output',ROOT/'run/seed.iso','-volid','cidata','-joliet','-rock',ROOT/'seed/user-data',ROOT/'seed/meta-data',ROOT/'seed/network-config'],e/'seed.log')
run(['dpkg-query','-W','-f=${Package} ${Version}\n','qemu-utils','xorriso','ubuntu-cloudimage-keyring','openssh-client','gpgv'],e/'host-packages.txt')
run(['uname','-a'],e/'host-uname.txt')
records={'source_url':URL,'image_sha256_authenticated':entries[IMAGE],'qemu_sha256':sha(QEMU),'slirp_sha256':sha(SLIRP),'keyring_sha256':sha(pathlib.Path('/usr/share/keyrings/ubuntu-cloudimage-keyring.gpg')),'artifacts':{}}
for group in ['base','firmware','roms','seed']:
 for p in (ROOT/group).iterdir():records['artifacts'][str(p.relative_to(ROOT))]=sha(p)
records['artifacts']['run/seed.iso']=sha(ROOT/'run/seed.iso')
records['artifacts']['private/id_ed25519.pub']=sha(ROOT/'private/id_ed25519.pub')
(e/'provenance.json').write_text(json.dumps(records,indent=2)+'\n')
print('Prepared verified isolated VM:',ROOT)
