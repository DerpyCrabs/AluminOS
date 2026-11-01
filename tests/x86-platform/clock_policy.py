"""Clock policy comes from closed image bytes/reviewed source+feature pins."""
import hashlib
import json
from pathlib import Path
import shlex

ROOT=Path(__file__).resolve().parents[2]
FRESH_FEATURE='native-x86-kvm-wall-clock'
LEGACY_CARGO='fe2cf115e136882d69722cd11214e3ab54fd57384802d275e06a0b8c97d9f011'
FRESH_PINS={
 'arch/x86_64/wall_clock.rs':'e171329ad2d3949e20d8861692cf8fd4a8f37950cde8283d42bbe5507b77b66b',
 'arch/x86_64/mod.rs':'137be4b69dbbdd846e394ede47ee05dfdd3367c9d6acb8a91df8d97496ed4ed8',
 'board/qemu-q35/network.rs':'222a9e264e7c40103140cf676147e318709584eec2b3f30ee993284d9193f5aa',
 'board/qemu-q35/mod.rs':'1a1d66ae3c12d4f1b8ddf29222c1cd8672b4f42bc8834baf8719f0381a699d47',
 'board/qemu-q35/browser-kvm-clock-launch-contract.txt':'65e2a0008aa613dbf8580f59639871a33eaeb4c1753eb67542f4cf372b9cc23b',
 'kernel/Cargo.toml':'86a9187e8638f60ef96ba73fba3ed96ba4ed9490b36428c411cad3ff125f843f',
 'kernel/src/browser_guest.rs':'b0a5434fd0fd80e42721f3d02ed866d54d59e8e735e7c930ede648fb58c08618',
 'kernel/src/frame_owner.rs':'b755cf572df9e1eb0a9dd583a2a59f87bc85ca283dc4a81f5a5c6ffcf5a0e7dc',
}
def sha(path):return hashlib.sha256(Path(path).read_bytes()).hexdigest()
def select(image):
    image=Path(image);contract=(image/'fat/launch-contract').read_bytes()
    files=json.loads((image/'source-manifest.json').read_text())['files']
    command=(image/'build-command.txt').read_text();tokens=shlex.split(command)
    features=[]
    for i,t in enumerate(tokens):
        if t=='--features':features.extend(tokens[i+1].split(','))
    allowed={'test-browser-gpu','test-browser-shell','test-browser-shell-input'}
    if len(features)!=len(set(features)) or not features or not set(features)<=allowed|{FRESH_FEATURE}:raise ValueError('closed x86 GPU feature set required')
    targets=[tokens[i+1] for i,t in enumerate(tokens[:-1]) if t=='--target']
    if len(targets)!=1 or Path(targets[0]).name!='x86_64-unknown-none.json':raise ValueError('actual x86 build target required')
    if contract==(ROOT/'board/qemu-q35/browser-kvm-clock-launch-contract.txt').read_bytes():
        if set(features)!=allowed|{FRESH_FEATURE} or any(files.get(n)!=h for n,h in FRESH_PINS.items()):raise ValueError('reviewed fresh clock source and exact features required')
        kind='fresh-kvm-pairing-v1'
    elif contract==(ROOT/'board/qemu-q35/browser-gpu-launch-contract.txt').read_bytes():
        if FRESH_FEATURE in features or files.get('kernel/Cargo.toml') not in (LEGACY_CARGO,FRESH_PINS['kernel/Cargo.toml']):raise ValueError('legacy policy cannot hide fresh/unknown feature graph')
        kind='legacy-browser-450'
    else:raise ValueError('explicit reviewed Q35 clock contract required')
    return dict(kind=kind,features=sorted(features),source_manifest_sha256=sha(image/'source-manifest.json'),contract_sha256=sha(image/'fat/launch-contract'),source_pins=FRESH_PINS if kind.startswith('fresh') else {'kernel/Cargo.toml':files['kernel/Cargo.toml']})
