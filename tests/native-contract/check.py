"""Focused dependency-direction regression. Run only on a Spark snapshot."""
from pathlib import Path
import tomllib

root = Path(__file__).resolve().parents[2]
contract = root / 'services/native'
manifest = tomllib.loads((contract / 'Cargo.toml').read_text())
assert manifest['package']['name'] == 'aluminos-native-services'
assert not any(k in manifest for k in ('dependencies', 'dev-dependencies', 'build-dependencies', 'target'))
source = (contract / 'src/lib.rs').read_text()
assert '#![no_std]' in source
assert 'pub unsafe trait NativeServices' in source
assert 'aluminos_libc' not in source and 'crate::' not in source
shim = (root / 'personality/libc/runtime/src/native.rs').read_text()
assert 'pub use aluminos_native_services::*;' in shim
assert 'pub unsafe trait' not in shim and 'pub enum' not in shim
for name in ('personality_backend', 'personality_threads'):
    source = (root / f'kernel/src/{name}.rs').read_text()
    assert 'aluminos_native_services::' in source, name
    assert 'aluminos_libc_native_runtime' not in source, name
runtime = tomllib.loads((root / 'personality/libc/runtime/Cargo.toml').read_text())
assert runtime['dependencies']['aluminos-native-services']['path'] == '../../../services/native'
print('PASS: native-owned dependency-free contract; personality re-export; backend/thread direct imports')
