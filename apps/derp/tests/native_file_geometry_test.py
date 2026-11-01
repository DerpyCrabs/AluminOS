"""Closed availability-profile geometry; synthetic records are not guest evidence."""
import importlib.util,unittest
from pathlib import Path
ROOT=Path(__file__).resolve().parents[3]
def load(name,path):
 spec=importlib.util.spec_from_file_location(name,path);m=importlib.util.module_from_spec(spec);spec.loader.exec_module(m);return m
geometry=load('files_geometry',ROOT/'apps/derp/native_file_geometry.py');shell=load('files_geometry_shell',ROOT/'scripts/shell_oracle.py');receipt=load('files_geometry_receipts',ROOT/'apps/derp/native_host_oracle.py')
BODY=(48,124,720,484);TITLE=(48,88,720,36);HANDLE=(756,596,12,12);REGIONS=[(48,124,720,472),(48,596,708,12)]
def paint(pixels,rect,color):
 x,y,w,h=rect
 for row in range(y,y+h):pixels[(row*1024+x)*3:(row*1024+x+w)*3]=bytes(color)*w

def title(pixels,rect):
 x,y,w,h=rect;paint(pixels,rect,(134,134,134));paint(pixels,(x+1,y+1,w-2,h-2),(233,233,233));paint(pixels,(x+20,y+10,10,10),(24,24,24))
def frame():
 p=bytearray(bytes((24,24,24))*1024*768);paint(p,(0,0,1024,40),(40,40,40));title(p,TITLE);paint(p,(72,174,16,14),(0,150,230));paint(p,HANDLE,(56,56,56));paint(p,(758,598,3,10),(137,164,197));return(1024,768,bytes(p))
def proof(kind,view,regions,pixels):
 value,count=shell.fingerprint(pixels,1024,768,regions);return f'shell-{kind} view={view} source={value:016x} output={value:016x} samples={count} nonuniform=true regions={regions!r}\n'
def serial(f,*,body=REGIONS,overlay=None,view=3):
 regions=overlay or[(0,0,1024,40),TITLE,HANDLE];return(f'derp-native launch view={view} status=0 producer=1 app=2 reopen=false\n'+proof('body',view,body,f[2])+f'shell-regions count={len(regions)}\n'+''.join(f'shell-region x={x} y={y} width={w} height={h}\n'for x,y,w,h in regions)+proof('overlay',2,regions,f[2]))
class ClosedGeometry(unittest.TestCase):
 def setUp(self):self.g=geometry.Geometry(geometry.UI_MANIFEST);self.f=frame();self.s=serial(self.f)
 def bounds(self,f=None,s=None,view=3):return self.g.body(f or self.f,s or self.s,view,shell,receipt)
 def test_gray_is_accepted_only_as_owned_focused_profile_chrome(self):self.assertEqual(self.bounds(),BODY)
 def test_wrong_target_and_missing_native_identity_cannot_borrow_same_pixels(self):
  for s,view in [(self.s,4),(self.s.split('\n',1)[1],3),(self.s+self.s.splitlines()[0]+'\n',3),(self.s+'derp-native closed view=3 result=Ok(())\n',3),(self.s+'derp-native launch view=4 status=0 producer=1 app=3 reopen=false\n'+proof('body',4,REGIONS,self.f[2]),3)]:
   with self.assertRaises(ValueError):self.bounds(s=s,view=view)
 def test_newer_owner_remains_live_until_all_ordered_retirement_acks(self):
  owned=self.s+'derp-native launch view=4 status=0 producer=1 app=3 reopen=false\n'+proof('body',4,REGIONS,self.f[2]);parts=['Shell retirement cancel view=4\n','Shell retirement collected view=4\n','Shell retirement barrier view=4\n','derp-native closed view=4 result=Ok(())\n']
  for end in range(4):
   with self.assertRaises(ValueError):self.bounds(s=owned+''.join(parts[:end]))
  self.assertEqual(self.bounds(s=owned+''.join(parts)),BODY)
  for skipped in range(4):
   with self.assertRaises(ValueError):self.bounds(s=owned+''.join(part for index,part in enumerate(parts)if index!=skipped))
  with self.assertRaises(ValueError):self.bounds(s=owned+parts[0]+parts[2]+parts[1]+parts[3])
  with self.assertRaises(ValueError):self.bounds(s=self.s+proof('body',4,REGIONS,self.f[2]))
  with self.assertRaises(ValueError):self.bounds(s=self.s+'Shell retirement cancel view=3\n')
  first,rest=self.s.split('\n',1)
  with self.assertRaises(ValueError):self.bounds(s=rest+first+'\n')
 def test_unfocused_wrong_theme_blank_and_ambiguous_keep_current_proofs_but_fail_chrome(self):
  for color in [(40,40,40),(55,122,190)]:
   pixels=bytearray(self.f[2]);paint(pixels,(49,89,718,34),color);f=(1024,768,bytes(pixels))
   with self.assertRaises(ValueError):self.bounds(f,serial(f))
  blank=(1024,768,bytes((24,24,24))*1024*768)
  with self.assertRaises(ValueError):self.bounds(blank,serial(blank))
  pixels=bytearray(self.f[2]);second=(100,630,300,36);title(pixels,second);f=(1024,768,bytes(pixels))
  with self.assertRaises(ValueError):self.bounds(f,serial(f,overlay=[(0,0,1024,40),TITLE,HANDLE,second]))
 def test_clipped_occluded_or_wrong_native_geometry_rejected(self):
  with self.assertRaises(ValueError):self.bounds((1000,768,self.f[2]))
  for body,overlay in [([(48,124,700,472),(48,596,700,12)],None),(REGIONS,[(0,0,1024,40),(48,88,700,36),HANDLE]),(REGIONS,[(0,0,1024,40),TITLE]),([(49,124,719,472),(49,596,707,12)],None)]:
   with self.assertRaises(ValueError):self.bounds(s=serial(self.f,body=body,overlay=overlay))
 def test_latest_body_and_overlay_reject_historical_matching_frame(self):
  pixels=bytearray(self.f[2]);paint(pixels,(100,124,200,60),(99,0,0));different=(1024,768,bytes(pixels))
  with self.assertRaises(ValueError):self.bounds(s=self.s+proof('body',3,REGIONS,different[2]))
  pixels=bytearray(self.f[2]);paint(pixels,(0,0,1024,40),(99,0,0))
  with self.assertRaises(ValueError):self.bounds(s=self.s+proof('overlay',2,[(0,0,1024,40),TITLE,HANDLE],bytes(pixels)))
 def test_current_modal_body_does_not_qualify_as_normal_rows(self):
  baseline=geometry.background(self.f,BODY);pixels=bytearray(self.f[2]);paint(pixels,(48,124,720,472),(22,22,22));f=(1024,768,bytes(pixels));s=serial(f)
  self.assertEqual(self.bounds(f,s),BODY) # Intentional Rename inspection may use its owned chrome.
  self.assertFalse(self.g.normal(f,s,3,shell,receipt,baseline,1,lambda *_:[180]))
  self.assertTrue(self.g.normal(self.f,self.s,3,shell,receipt,baseline,1,lambda *_:[180]))
 def test_wrong_profile_not_general_gray_acceptance(self):
  with self.assertRaises(ValueError):geometry.Geometry('0'*64)
class SparseBody(unittest.TestCase):
 def test_sparse_body_missed_by_grid_still_requires_exact_latest_fingerprint(self):
  gate=load('sparse_grid_gate',ROOT/'apps/derp/native_file_gate.py');f=frame();s=serial(f).replace('nonuniform=true','nonuniform=false',1)
  self.assertTrue(gate.current_body(f,s,3,shell));self.assertEqual(geometry.Geometry(geometry.UI_MANIFEST).body(f,s,3,shell,receipt),BODY)
  self.assertFalse(gate.current_body(f,s,4,shell));self.assertFalse(gate.current_body(f,s,3,shell,after=len(s)))
  pixels=bytearray(f[2]);paint(pixels,(48,124,1,1),(99,0,0));changed=(1024,768,bytes(pixels));self.assertFalse(gate.current_body(changed,s,3,shell))
  with self.assertRaises(ValueError):geometry.Geometry(geometry.UI_MANIFEST).body(f,s+proof('body',3,REGIONS,changed[2]),3,shell,receipt)
 def test_uniform_body_cannot_borrow_nonuniform_chrome_or_pixels_outside_regions(self):
  gate=load('uniform_body_gate',ROOT/'apps/derp/native_file_gate.py');pixels=bytearray(frame()[2])
  for region in REGIONS:paint(pixels,region,(24,24,24))
  # Focused title, resize handle and colored desktop remain nonuniform outside.
  f=(1024,768,bytes(pixels));s=serial(f).replace('nonuniform=true','nonuniform=false',1)
  self.assertFalse(gate.current_body(f,s,3,shell))
  self.assertFalse(gate.current_body(f,s.replace('nonuniform=false','nonuniform=true',1),3,shell))
  with self.assertRaises(ValueError):geometry.Geometry(geometry.UI_MANIFEST).body(f,s,3,shell,receipt)
 def test_current_popup_does_not_make_sparse_body_eligible(self):
  gate=load('popup_sparse_gate',ROOT/'apps/derp/native_file_gate.py');f=frame();s=serial(f,overlay=[(0,0,1024,40),TITLE,HANDLE,(650,53,360,376)]).replace('nonuniform=true','nonuniform=false',1)
  self.assertTrue(gate.current_body(f,s,3,shell)) # Body ownership and popup policy are separate.
  with self.assertRaises(ValueError):geometry.Geometry(geometry.UI_MANIFEST).body(f,s,3,shell,receipt)
 def test_actual_payload_all_compatible_prefixes_keep_path_ready_and_geometry_checks(self):
  import os,json,hashlib,ast,re
  from urllib.parse import quote
  cap=os.environ.get('ALUMINOS_SPARSE_PAYLOAD_REPLAY')
  if cap is None:self.skipTest('actual retained capsule required')
  cap=Path(cap);raw=(cap/'native-files-08-text-137.ppm').read_bytes();self.assertEqual(hashlib.sha256(raw).hexdigest(),'777917b598a1fb3117aa7fc0ad433ce6be1823c1d323340e8b2d8134dded2cf4')
  ppm=load('sparse_ppm',ROOT/'tests/desktop-ux/oracle.py');gate=load('sparse_actual_gate',ROOT/'apps/derp/native_file_gate.py');native=load('sparse_actual_native',ROOT/'apps/derp/native_oracle.py');platform=load('sparse_actual_platform',ROOT/'apps/derp/native_platform.py');f=ppm.parse_ppm(raw);trace=(cap/'serial.log').read_text(errors='replace');after=json.loads((cap/'actions.json').read_text())['native-files-07-open-text'];metadata=json.loads((cap/'capture-metadata.json').read_text())['native-files-08-text-137.ppm']
  self.assertNotIn('serial_end',metadata) # Old failure lacks an exact capture boundary; never invent it.
  self.assertTrue(gate.fresh_observation(metadata,f,metadata['started_ns']-1));self.assertFalse(gate.fresh_observation(metadata,f,metadata['started_ns']))
  host=ast.parse((ROOT/'apps/derp/native_host.py').read_text());loaded=next(n for n in ast.walk(host)if isinstance(n,ast.FunctionDef)and n.name=='loaded');env={'platform':platform,'shell':shell,'receipt':receipt,'files':gate,'file_geometry':geometry.Geometry(geometry.UI_MANIFEST)};exec(compile(ast.Module(body=[loaded],type_ignores=[]),'actual-native-host-loaded','exec'),env)
  driver=gate.Driver({'loaded':env['loaded'],'geometry':env['file_geometry'],'shell':shell,'receipt':receipt});tree=ast.parse((ROOT/'apps/derp/native_file_gate.py').read_text());method=next(n for n in ast.walk(tree)if isinstance(n,ast.FunctionDef)and n.name=='open_text');predicate=next(n for n in ast.walk(method)if isinstance(n,ast.Lambda)and any(isinstance(x,ast.NamedExpr)for x in ast.walk(n)));scope={'launch':gate.launch,'after':after,'c':{'native':native,'receipt':receipt},'path':'Source/payload.txt','quote':quote,'self':driver};check=eval(compile(ast.Expression(body=predicate),'actual-open-text-predicate','eval'),scope)
  prefixes=[]
  for end in [m.end()for m in re.finditer('\n',trace)if m.end()>after]:
   serial=trace[:end]
   if gate.launch(serial,after)==6 and native.ready_for_view(serial,6)and receipt.response(serial,'GET','/api/files/text?path=Source%2Fpayload.txt',after=after):prefixes.append(serial)
  self.assertEqual(len(prefixes),48)
  for serial in prefixes:
   self.assertTrue(check(f,serial));scope['path']='Source/other.txt';self.assertFalse(check(f,serial));scope['path']='Source/payload.txt'
   self.assertFalse(check(f,re.sub(r'derp-native ready view=6(?=\s|$)','derp-native ready view=99',serial)))
   self.assertFalse(check(f,serial.replace('derp-native launch view=6 ','derp-native launch view=99 ')))
  serial=prefixes[-1];pixels=bytearray(f[2]);paint(pixels,(48,124,1,1),(99,0,0));changed=(1024,768,bytes(pixels));self.assertFalse(check(changed,serial));self.assertFalse(check(f,serial+proof('body',6,REGIONS,changed[2])))
  overlay=[(0,0,1024,40),TITLE,HANDLE,(650,53,360,376)];popup=f'shell-regions count={len(overlay)}\n'+''.join(f'shell-region x={x} y={y} width={w} height={h}\n'for x,y,w,h in overlay)+proof('overlay',2,overlay,f[2]);self.assertFalse(check(f,serial+popup))
if __name__=='__main__':unittest.main()
