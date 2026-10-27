#!/usr/bin/env python3
"""Remote-only bounded AArch64 stack prolog/call evidence, no guest run."""
import hashlib,json,re,subprocess,sys
from pathlib import Path
elf=Path(sys.argv[1]);out=Path(sys.argv[2]);out.mkdir()
syms=[]
for line in subprocess.check_output(['nm','-n','-C',str(elf)],text=True).splitlines():
 m=re.match(r'([0-9a-f]+) [tT] (.*)',line)
 if m:syms.append((int(m[1],16),m[2]))
patterns=['::entry','browser_guest','personality_threads','IdentityIndex','ManifestLookup','canonical_leaf_run','::canonical_run','validate_span','::intentions','::location','kernel_main','prepare_with_shared_firmware','extend_mapping_inner','::change_owned','::map_owned','::unmap_owned','::protect_owned','::initialize_final','::build','::publish','::inspect','preflight_extension','boot_manifest','takeover_inner','owned_view_smoke','runtime_smoke','mapping_smoke','::walk','::protect_owned','frame_owner','owned_ranges','allocate_aligned','::aligned','publish_view_layout','map_zeroed','AnonAllocateAligned','AllocateTcb','PrepareStack','aluminos_libc_v1_Clone','anon_allocate_aligned','aligned_pages','::reserve','NumericFramePool']
records=[]
for i,(addr,name) in enumerate(syms):
 if not ('aluminos_kernel' in name or 'aluminos_memory' in name or name in ('kernel_main','aluminos_libc_v1_AnonAllocateAligned','aluminos_libc_v1_AllocateTcb','aluminos_libc_v1_Clone','aluminos_libc_v1_PrepareStack')):continue
 if not any(p in name for p in patterns):continue
 end=syms[i+1][0] if i+1<len(syms) else addr+1024
 text=subprocess.check_output(['objdump','-d','-C','--no-show-raw-insn',f'--start-address={addr}',f'--stop-address={end}',str(elf)],text=True)
 lines=text.splitlines();instructions=[l for l in lines if re.match(r'^\s*[0-9a-f]+:\s',l)];prolog=[];frame=0;probe=False
 for line in instructions[:50]:
  prolog.append(line)
  if re.search(r'\bbl\b|\bblr\b',line):break
  m=re.search(r'\bsub\s+x9, sp, #0x([0-9a-f]+), lsl #12',line)
  if m:frame+=int(m[1],16)*4096;probe=True;continue
  m=re.search(r'\[sp, #-(\d+)\]!',line)
  if m:frame+=int(m[1]);continue
  m=re.search(r'\bsub\s+sp, sp, #0x([0-9a-f]+)(, lsl #12)?',line)
  if m:
   n=int(m[1],16)*(4096 if m[2] else 1)
   if not(probe and n==4096):frame+=n
 calls=re.findall(r'\bbl\s+[0-9a-f]+ <([^\n]+)>',text)
 record=dict(address=hex(addr),name=name,frame_bytes=frame,prolog=prolog,calls=calls)
 records.append(record)
(out/'frames.json').write_text(json.dumps(records,indent=2)+'\n')
(out/'elf.sha256').write_text(hashlib.file_digest(elf.open('rb'),'sha256').hexdigest()+'  '+str(elf)+'\n')
for row in records:
 if row['frame_bytes']>=30000:print(row['frame_bytes'],row['name'])
