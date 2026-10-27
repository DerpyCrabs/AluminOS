#!/usr/bin/env python3
"""Extract pinned upstream pure value codec for web structured-clone only.
No transport/File/anonymous-fd/shared-queue code is copied. Original BSD notices
remain. This does not change the engine's structured serialize/deserialize algorithms.
"""
import os,re,socket
from pathlib import Path
if socket.gethostname().split('.')[0]!='spark-a862':raise SystemExit('Spark 2 only')
w=Path(os.environ.get('CXX_WORK',str(Path.home()/'Projects/AluminOS-cxx-entry')));r=w/'native-source/ladybird';out=r/'Libraries/AluminOSBrowser/CloneCodec'
def endblock(s,pos):
 masked=re.sub(r'//[^\n]*|/\*[\s\S]*?\*/|"(?:\\.|[^"\\])*"',lambda m:' '*len(m[0]),s)
 a=masked.index('{',pos);n=1;i=a+1
 while n:
  n+=(masked[i]=='{')-(masked[i]=='}');i+=1
 return i
for name in ['Concepts.h','Encoder.h','Encoder.cpp','Decoder.h','Decoder.cpp']:
 s=(r/'Libraries/LibIPC'/name).read_text()
 s=re.sub(r'#include <(?:LibIPC/File.h|LibCore/(?:AnonymousBuffer|SharedCircularQueue|Socket|System|Proxy).h)>\n','',s)
 # Remove complete declarations/definitions of transport-only specializations.
 for pattern in [r'template<>\s*ErrorOr<(?:void|File|Core::AnonymousBuffer|Core::ProxyData)>\s+(?:encode|decode)[^\n]*(?:File const&|Core::AnonymousBuffer|Core::ProxyData)[^\n]*',r'template<>\s*ErrorOr<(?:File|Core::AnonymousBuffer|Core::ProxyData)> decode[^\n]*',r'template<Concepts::SharedSingleProducerCircularQueue T>']:
  while (m:=re.search(pattern,s)):
   start=m.start();semi=s.find(';',start);brace=s.find('{',start)
   end=semi+1 if semi>=0 and (brace<0 or semi<brace) else endblock(s,start)
   s=s[:start]+s[end:]
 if name=='Encoder.h':
  start=s.index('    ErrorOr<void> append_file_descriptor');s=s[:start]+s[endblock(s,start):]
 if name=='Decoder.h':
  s=s.replace('Decoder(Stream& stream, Queue<File>& files)','Decoder(Stream& stream)').replace('        , m_files(files)\n','').replace('    Queue<File>& files() { return m_files; }\n','').replace('    Queue<File>& m_files;\n','')
 if name=='Concepts.h':
  s=re.sub(r'template<typename T>\nconstexpr inline bool IsSharedSingleProducerCircularQueue = false;\ntemplate<typename T, size_t Size>\nconstexpr inline bool IsSharedSingleProducerCircularQueue<Core::SharedSingleProducerCircularQueue<T, Size>> = true;','',s)
  s=re.sub(r'template<typename T>\nconcept SharedSingleProducerCircularQueue = Detail::IsSharedSingleProducerCircularQueue<T>;','',s)
 s=s.replace('LibIPC/','AluminOSBrowser/CloneCodec/').replace('namespace IPC','namespace CloneCodec').replace('IPC::','CloneCodec::')
 if name in ('Encoder.h','Decoder.h'):
  s=s.replace('#pragma once','#pragma once\n#include <AK/Stream.h>\n#include <AK/Time.h>\n#include <LibURL/URL.h>')
 assert 'clone_fd' not in s and 'take_fd' not in s and 'Queue<File>' not in s,name
 dest=out/name
 if not dest.exists() or dest.read_text()!=s:
  dest.write_text(s)
