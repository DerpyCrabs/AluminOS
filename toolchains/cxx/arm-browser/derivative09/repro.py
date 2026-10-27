#!/usr/bin/env python3
"""Spark1 host Fontconfig 2.15 literal query reproduction; no browser or guest."""
import ctypes as c,json,socket
from pathlib import Path
assert socket.gethostname().split('.')[0]=='spark-13c3'
f=c.CDLL('libfontconfig.so.1')
def bind(name,args,ret):
 fn=getattr(f,name);fn.argtypes=args;fn.restype=ret;return fn
ptr=c.c_void_p; string=c.c_char_p; integer=c.c_int
create=bind('FcConfigCreate',[],ptr);parse=bind('FcConfigParseAndLoadFromMemory',[ptr,string,integer],integer)
build=bind('FcConfigBuildFonts',[ptr],integer);nameparse=bind('FcNameParse',[string],ptr)
pcreate=bind('FcPatternCreate',[],ptr);add=bind('FcPatternAddString',[ptr,string,string],integer)
sub=bind('FcConfigSubstitute',[ptr,ptr,integer],integer);default=bind('FcDefaultSubstitute',[ptr],None)
boolean=bind('FcPatternAddBool',[ptr,string,integer],integer);match=bind('FcFontMatch',[ptr,ptr,c.POINTER(integer)],ptr)
get=bind('FcPatternGetString',[ptr,string,integer,c.POINTER(string)],integer);destroy=bind('FcPatternDestroy',[ptr],None)
config=create();xml=(Path(__file__).parent/'fonts.conf').read_bytes().replace(b'/res/fonts',b'/usr/share/fonts/truetype/liberation')
assert parse(config,xml,1) and build(config)
def family(p):
 value=string();assert get(p,b'family',0,c.byref(value))==0;return value.value.decode()
rows=[]
for name in (b'sans-serif',b'serif',b'monospace'):
 for literal in (False,True):
  p=pcreate() if literal else nameparse(name)
  if literal:assert add(p,b'family',name)
  parsed=family(p);assert sub(config,p,0);default(p);assert boolean(p,b'scalable',1) and boolean(p,b'variable',0)
  result=integer();matched=match(config,p,c.byref(result));assert matched
  rows.append(dict(query=name.decode(),literal=literal,parsed_family=parsed,matched_family=family(matched),result=result.value))
  destroy(matched);destroy(p)
assert rows[0]['parsed_family']=='sans' and rows[0]['matched_family']=='Liberation Mono'
assert rows[1]['parsed_family']=='sans-serif' and rows[1]['matched_family']=='Liberation Sans'
assert rows[2]['matched_family']==rows[3]['matched_family']=='Liberation Serif'
assert rows[4]['matched_family']==rows[5]['matched_family']=='Liberation Mono'
print(json.dumps(rows,indent=2))
