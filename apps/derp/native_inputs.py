"""Explicit authenticated native frontend/Library launch inputs; no defaults.

Validation happens before output creation/build/guest effects. Kernel/build.rs
independently authenticates and owns the exact bytes before compiling tables.
"""
import importlib.util
from pathlib import Path
NAMES=('ALUMINOS_DERP_ASSETS','ALUMINOS_DERP_ASSET_MANIFEST','ALUMINOS_DERP_ASSET_SHA256','ALUMINOS_DERP_LIBRARY','ALUMINOS_DERP_LIBRARY_MANIFEST','ALUMINOS_DERP_LIBRARY_SHA256')
def add_arguments(parser):
    for name in ('native-assets','native-manifest','native-sha256','native-library','library-manifest','library-sha256'):parser.add_argument('--'+name)
def validate(args):
    module=Path(__file__).with_name('bundle.py');spec=importlib.util.spec_from_file_location('derp_input_bundle',module);bundle=importlib.util.module_from_spec(spec);spec.loader.exec_module(bundle)
    groups=((args.native_assets,args.native_manifest,args.native_sha256),(args.native_library,args.library_manifest,args.library_sha256));environment={};receipt={}
    if any(value is not None for value in groups[1]) and not all(value is not None for value in groups[0]):raise ValueError('native Library input requires explicit frontend inputs')
    for index,(root,manifest,sha)in enumerate(groups):
        if root is None and manifest is None and sha is None:continue
        if root is None or manifest is None or sha is None:raise ValueError('native bundle requires directory, manifest and explicit SHA256 together')
        # Do not resolve away the final symlink before regular-file validation.
        root=Path(root).absolute();manifest=Path(manifest).absolute();files=bundle.authenticate(root,manifest,sha,library=index==1)
        environment.update(zip(NAMES[index*3:index*3+3],map(str,(root,manifest,sha))))
        receipt['library' if index else 'frontend']={'root':str(root),'manifest':str(manifest),'sha256':sha,'files':len(files),'bytes':sum(map(len,files.values()))}
    return environment,receipt

def apply(environment,explicit):
    for name in NAMES:environment.pop(name,None)
    environment.update(explicit)
