"""Authenticate build-only native image and a closed ARM launch template.

No VM/server is started. Only a private FAT clock scalar is refreshed at launch;
source snapshots, original images and the read-only candidate stay untouched.
"""
import hashlib,json,os,re,shlex,shutil,stat,importlib.util
from pathlib import Path
ROOT=Path(__file__).resolve().parents[2]
_spec=importlib.util.spec_from_file_location('native_file_bundle',ROOT/'apps/derp/bundle.py');bundle=importlib.util.module_from_spec(_spec);_spec.loader.exec_module(bundle)
FILES_FRONTEND='608fe7525890b86d6d0ccc419c680555a1751bfdb016c5c283f70833c5037214'
FILES_LIBRARY='76013bdbca68650bf92ad4e4faf511779f21c29feaa6c1a6b77173453d44ef63'
CANDIDATE='c7526e62d5e19de1920c9a044a937ad596624409afa88214089acf5bbfae4674'
CANDIDATES={
    'gcrootdiagnostic01':CANDIDATE,
    'contextinitialized-runtime01':'cb26a4377a1fe6315e9c70902d36140ffdf5c9586cc6da1e8184a7d66a393411',
    'contextinitialized-reserve01':'099cbabbc7f07d0a96641cfd5b506f145782b5bfb10b32cddfdb362ca2bf2f5d',
}
def candidate(selector):
    if selector is None:selector='gcrootdiagnostic01@'+CANDIDATE
    parts=selector.split('@')
    if len(parts)!=2 or parts[0]not in CANDIDATES or parts[1]!=CANDIDATES[parts[0]]:raise ValueError('explicit closed native candidate required')
    return parts
FILES={'kernel','limine.conf','launch-contract','EFI/BOOT/BOOTAA64.EFI','boot-time','https-root.der','https-nonce','browser-resources.tar'}
def sha(path):return hashlib.sha256(path.read_bytes()).hexdigest()
def regular(path):
    if path.is_symlink() or not stat.S_ISREG(path.lstat().st_mode):raise ValueError('regular authenticated input required: '+str(path))
def verify(path,expected):
    regular(path)
    if sha(path)!=expected:raise ValueError('authenticated input changed: '+str(path))
def inventory(root):
    if root.is_symlink() or not root.is_dir():raise ValueError('real input directory required')
    result={}
    for path in root.rglob('*'):
        if path.is_symlink():raise ValueError('symlink in native image')
        if path.is_dir():continue
        regular(path);result[path.relative_to(root).as_posix()]=sha(path)
    return result

def workflow_inputs(workflow,selected,data_receipt,data_sha):
    if workflow=='basic' and data_receipt is None and data_sha is None:return {'workflow':'basic'}
    if workflow!='files' or selected[0]not in ('contextinitialized-runtime01','contextinitialized-reserve01') or data_receipt is None or not re.fullmatch('[0-9a-f]{64}',data_sha or ''):raise ValueError('file workflow requires explicit initialized candidate and pinned data')
    def owned(path):
        path=Path(path).absolute()
        if path.resolve()!=path or not any(path.is_relative_to(ROOT/name)for name in ('target','artifacts')):raise ValueError('owned canonical native file data required')
        return path
    if candidate('@'.join(selected))!=list(selected):raise ValueError('closed native file candidate required')
    data_receipt=owned(data_receipt);verify(data_receipt,data_sha);data=json.loads(data_receipt.read_text(),object_pairs_hook=bundle.closed_object)
    if set(data)!={'stage','candidate','candidate_store','candidate_frozen_inputs','frontend','library','fixture_hashes'}or data['candidate']!='@'.join(selected):raise ValueError('closed native file data/candidate differs')
    for name,expected,count,keys in [('frontend',FILES_FRONTEND,66,{'root','manifest','sha256','files','original_provenance_sha256'}),('library',FILES_LIBRARY,6,{'root','manifest','sha256','files','bytes'})]:
        record=data[name]
        if set(record)!=keys or record['sha256']!=expected or type(record['files'])is not int or record['files']!=count:raise ValueError('native file data manifest/count differs')
        files=bundle.authenticate(owned(record['root']),owned(record['manifest']),expected,library=name=='library')
        if len(files)!=count:raise ValueError('native file data exact set differs')
        if name=='library' and (sum(map(len,files.values()))!=record['bytes']or {name:hashlib.sha256(value).hexdigest()for name,value in files.items()}!=data['fixture_hashes']):raise ValueError('native Library data/bytes differ')
    if data['frontend']['original_provenance_sha256']!='9d4f0fca8d133906bcb9f52fc1f2d8a6d7c098d94b7a6d6ebd69c8547421400e':raise ValueError('fresh compiled ABI provenance differs')
    return {'workflow':'files','data_receipt_sha256':data_sha,'frontend_manifest_sha256':FILES_FRONTEND,'library_manifest_sha256':FILES_LIBRARY,'library_files':6,'max_run_seconds':240}

def prepared_workflow(out,document):
    if 'bundle_sha256'in document:verify(Path(bundle.__file__),document['bundle_sha256'])
    mode=document.get('workflow','basic')
    if mode=='basic':return {'workflow':'basic'}
    if 'bundle_sha256'not in document:raise ValueError('file capsule bundle helper pin required')
    selected=candidate(document.get('candidate_selector'))
    if document.get('candidate_sha256')!=selected[1]:raise ValueError('sealed native candidate differs')
    return workflow_inputs(mode,selected,Path(out)/'data-receipt.json',document.get('data_receipt_sha256'))

def prepare(invocation,template,out,kernel_sha,*,candidate_selector=None,workflow="basic",data_receipt=None,data_sha=None):
    if os.uname().machine!='aarch64':raise ValueError('assigned ARM KVM host required')
    invocation,template,out=map(lambda path:Path(path).absolute(),(invocation,template,out))
    if any(path.resolve()!=path for path in (invocation,template,out)):raise ValueError('canonical owned paths required')
    if not re.fullmatch('[0-9a-f]{64}',kernel_sha or ''):raise ValueError('explicit lowercase kernel SHA256 required')
    if not invocation.is_relative_to(ROOT/'target/xtask/logs') or not template.is_relative_to(ROOT/'target/xtask/logs'):raise ValueError('owned xtask invocation/template required')
    if not any(out.is_relative_to(ROOT/name) for name in ('target','artifacts')) or out.exists():raise ValueError('fresh ignored output required')
    candidate_id,candidate_sha=candidate(candidate_selector)
    workflow_record=workflow_inputs(workflow,[candidate_id,candidate_sha],data_receipt,data_sha)
    source=invocation/'source';manifest=json.loads((invocation/'source-manifest.json').read_text())['files']
    for name in ('kernel/src/derp_native.rs','kernel/src/browser_services.rs','xtask/https_fixture.py','board/qemu-virt/browser-gpu-launch-contract.txt'):
        verify(source/name,manifest[name])
    verify(invocation/'browser-inputs/candidate-evidence/descriptor.json',candidate_sha)
    fat=invocation/'build/aarch64/browser-gpu/fat';hashes=inventory(fat)
    if set(hashes)!=FILES or hashes['kernel']!=kernel_sha:raise ValueError('closed populated native FAT/kernel required')
    verify(invocation/'browser-kernel.elf',kernel_sha)
    if workflow=='files':
        kernel=(invocation/'browser-kernel.elf').read_bytes()
        if any(pin.encode()not in kernel for pin in (FILES_FRONTEND,FILES_LIBRARY)):raise ValueError('native file manifest pins absent from actual kernel')
    contract_path=source/'board/qemu-virt/browser-gpu-launch-contract.txt'
    if (fat/'launch-contract').read_bytes()!=contract_path.read_bytes():raise ValueError('native image launch contract differs')
    contract=dict(line.split('=',1) for line in contract_path.read_text().splitlines() if '=' in line)
    args=shlex.split((template/'command.txt').read_text())
    if args[:1]==['cd']:
        if len(args)<4 or args[2]!='&&':raise ValueError('recorded command prefix differs')
        args=args[3:]
    env={}
    if args[0].startswith('LD_LIBRARY_PATH='):env['LD_LIBRARY_PATH']=args.pop(0).split('=',1)[1]
    for flag in ('-qmp','-vnc'):
        while flag in args:index=args.index(flag);del args[index:index+2]
    args=[arg for arg in args if arg!='-S']
    import importlib.util
    spec=importlib.util.spec_from_file_location('native_platform',ROOT/'apps/derp/native_platform.py');platform=importlib.util.module_from_spec(spec);spec.loader.exec_module(platform);platform.validate_replay('aarch64',args)
    verify(Path(args[0]),contract['qemu-sha256'])
    if not args[args.index('-machine')+1].startswith('virt-8.2,gic-version=3,acpi=on,secure=off,virtualization=off'):raise ValueError('ARM machine differs')
    if any(arg.startswith(('wav,','virtio-sound-pci')) for arg in args):raise ValueError('audio needs separate qualified profile')
    disks=[(i,arg) for i,arg in enumerate(args) if 'file=fat:ro:' in arg]
    if len(disks)!=1:raise ValueError('one immutable FAT drive required')
    code=[(i,arg) for i,arg in enumerate(args) if 'if=pflash' in arg and 'readonly=on' in arg];variables=[(i,arg) for i,arg in enumerate(args) if 'if=pflash' in arg and 'readonly=on' not in arg]
    if len(code)!=1 or len(variables)!=1:raise ValueError('one CODE and one private VARS required')
    verify(Path(code[0][1].split('file=',1)[1]),contract['aavmf-code-sha256'])
    if args.count('-L')!=1:raise ValueError('one frozen ROM path required')
    rom=Path(args[args.index('-L')+1])/'vgabios-ramfb.bin';verify(rom,contract['ramfb-legacy-rom-sha256'])
    slirp=Path('/home/crab/qemu-arm-net/sysroot/usr/lib/aarch64-linux-gnu/libslirp.so.0.4.0');verify(slirp,contract['libslirp-sha256']);env['LD_LIBRARY_PATH']=str(slirp.parent)
    vars_source=source/'toolchains/firmware/arm/evidence/artifacts/AAVMF_VARS.no-net.fd';verify(vars_source,contract['aavmf-pristine-vars-sha256'])
    inventory(fat.parent/'https')
    out.mkdir(parents=True);shutil.copytree(fat,out/'fat');shutil.copytree(fat.parent/'https',out/'https')
    shutil.copyfile(vars_source,out/'VARS.fd');(out/'VARS.fd').chmod(0o600)
    args[disks[0][0]]=disks[0][1].split('file=fat:ro:',1)[0]+'file=fat:ro:'+str(out/'fat')
    args[variables[0][0]]=variables[0][1].split('file=',1)[0]+'file='+str(out/'VARS.fd')
    gpu=[i+1 for i,arg in enumerate(args[:-1]) if arg=='-device' and args[i+1].split(',')[0]=='virtio-gpu-pci']
    if len(gpu)!=1:raise ValueError('one GPU required')
    parts=args[gpu[0]].split(',')
    for key,value in [('xres','1024'),('yres','768')]:
        values=[part for part in parts[1:] if part.startswith(key+'=')]
        if values and values!=[key+'='+value]:raise ValueError('native fixture requires 1024x768 initial mode')
        if not values:parts.append(key+'='+value)
    args[gpu[0]]=','.join(parts)
    # No historical readiness stamp may qualify a newly owned fixture.
    (out/'https/ready').unlink(missing_ok=True)
    shutil.copyfile(source/'xtask/https_fixture.py',out/'fixture.py')
    receipt={'version':1,'invocation':str(invocation),'template':str(template),'kernel_sha256':kernel_sha,'candidate_sha256':candidate_sha,'candidate_selector':candidate_id+'@'+candidate_sha,'image':hashes,'argv':args,'environment':env,'fixture_sha256':sha(out/'fixture.py'),'qemu_sha256':contract['qemu-sha256'],'source_manifest_sha256':sha(invocation/'source-manifest.json'),'preparer_sha256':sha(Path(__file__)),'guest_started':False}
    receipt.update(workflow_record,bundle_sha256=sha(Path(bundle.__file__)))
    if workflow=='files':shutil.copyfile(data_receipt,out/'data-receipt.json')
    (out/'prepared.json').write_text(json.dumps(receipt,indent=2)+'\n');return receipt

def claim_run(out,prepared_sha):
    """Crash-persistent exclusive one-run admission, before clock/VM effects.

    A failed write/fsync keeps the claim, never reopening admission implicitly.
    The prepared descriptor is immutable and is not the crash-recovery lock.
    """
    import time
    path=Path(out)/'run.claim'
    descriptor=os.open(path,os.O_WRONLY|os.O_CREAT|os.O_EXCL,0o600)
    with os.fdopen(descriptor,'w')as stream:
        stream.write(json.dumps({'version':1,'prepared_sha256':prepared_sha,'pid':os.getpid(),'time_ns':time.time_ns()})+'\n');stream.flush();os.fsync(stream.fileno())
    directory=os.open(out,os.O_RDONLY|os.O_DIRECTORY)
    try:os.fsync(directory)
    finally:os.close(directory)

def freeze_helpers(out,paths):
    """Retain every executed repo-local module under its original relative path."""
    destination=Path(out)/'executed-helpers';destination.mkdir();records={}
    for path in paths:
        path=Path(path).absolute();regular(path)
        if path.resolve()!=path or not path.is_relative_to(ROOT):raise ValueError('owned executed helper required')
        relative=path.relative_to(ROOT);expected=sha(path);copy=destination/relative;copy.parent.mkdir(parents=True,exist_ok=True);shutil.copyfile(path,copy);verify(copy,expected);records[relative.as_posix()]=expected
    (destination/'manifest.json').write_text(json.dumps({'algorithm':'sha256','files':records},indent=2)+'\n');return records
