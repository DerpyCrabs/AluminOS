#!/usr/bin/env python3
"""Export actual native CPU+font archives, not a GPU/codec feature substitute."""
import os, shutil, socket, sys
from pathlib import Path
if socket.gethostname().split('.')[0] != 'spark-a862': raise SystemExit('Spark 2 only')
a=sys.argv[1]
if a not in ('aarch64','x86_64'): raise SystemExit('Bad arch')
w=Path(os.environ.get('CXX_WORK',str(Path.home()/'Projects/AluminOS-cxx-entry')))
p=w/f'sysroots/{a}/usr';source=w/'native-source/skia';dest=p/'include/skia'
# Preserve actual upstream header layout; no generated declarations or host headers.
for subtree in ('include','modules/skcms','modules/skshaper/include','modules/skunicode/include'):
    shutil.copytree(source/subtree,dest/subtree,dirs_exist_ok=True)
config=p/'lib/cmake/AluminOSSkia';config.mkdir(parents=True,exist_ok=True)
(config/'AluminOSSkiaConfig.cmake').write_text('''# Generated for the exact static CPU+font configuration in skia-args.py.
get_filename_component(_root "${CMAKE_CURRENT_LIST_DIR}/../../.." ABSOLUTE)
add_library(AluminOS::Skia STATIC IMPORTED)
set_target_properties(AluminOS::Skia PROPERTIES
  IMPORTED_LOCATION "${_root}/lib/aluminos/libskia-raster-fonts.a"
  INTERFACE_INCLUDE_DIRECTORIES "${_root}/include/skia;${_root}/include/skia/include;${_root}/include/skia/modules/skshaper/include;${_root}/include/skia/modules/skunicode/include;${_root}/include/harfbuzz;${_root}/include/freetype2"
  INTERFACE_COMPILE_DEFINITIONS "SK_BUILD_FOR_UNIX;SK_DISABLE_LEGACY_NONCONST_SERIAL_PROCS;SK_GAMMA_APPLY_TO_A8;SK_SHAPER_HARFBUZZ_AVAILABLE;SK_SHAPER_UNICODE_AVAILABLE;SK_SHAPER_PRIMITIVE_AVAILABLE"
  INTERFACE_LINK_LIBRARIES "${_root}/lib/aluminos/libskshaper.a;${_root}/lib/aluminos/libskunicode_icu.a;${_root}/lib/aluminos/libskunicode_core.a;${_root}/lib/libfontconfig.a;${_root}/lib/libexpat.a;${_root}/lib/libfreetype.a;${_root}/lib/libharfbuzz.a;${_root}/lib/libicuuc.a;${_root}/lib/libicui18n.a;${_root}/lib/libicudata.a;${_root}/lib/libz.a")
''')
