"""Focused dependency-direction regression. Run only on a Spark snapshot."""
from pathlib import Path
import tomllib

root = Path(__file__).resolve().parents[2]
contract = root / 'services/native'
manifest = tomllib.loads((contract / 'Cargo.toml').read_text())
assert manifest['package']['name'] == 'aluminos-native-services'
assert not any(k in manifest for k in ('dependencies', 'dev-dependencies', 'build-dependencies', 'target'))
runtime = tomllib.loads((root / 'personality/libc/runtime/Cargo.toml').read_text())
assert runtime['dependencies']['aluminos-native-services']['path'] == '../../../services/native'
print('PASS: native contract has no dependencies; runtime declares the shared contract')
