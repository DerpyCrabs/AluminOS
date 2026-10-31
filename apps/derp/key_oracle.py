"""Finite copied-app Window boundary diagnostics; not a focus repair."""
import json,re
from scheduler_oracle import unique_object
PREFIX=re.compile(r'Derp close callback rejected for view (\d+): (DERP-KEY-SNAPSHOT (\{.*\}))\s*$')
def snapshot(line):
 match=PREFIX.search(line)
 if not match or len(match[2].encode())>8192:return None
 try:value=json.loads(match[3],object_pairs_hook=unique_object)
 except (ValueError,TypeError):return None
 if not isinstance(value,dict) or set(value)!={'overflow','rows','active'} or value['overflow'] is not False:return None
 rows=value['rows'];active=value['active']
 if not isinstance(rows,list) or len(rows)>16:return None
 for row in rows:
  if not isinstance(row,list) or len(row)!=8 or not isinstance(row[0],str) or len(row[0])>32:return None
  if any(type(row[i]) is not bool for i in (1,2,3,4,6,7)):return None
  if row[5] is not None and (not isinstance(row[5],str) or len(row[5])>32):return None
 if active is not None:
  if not isinstance(active,list) or len(active)!=4 or type(active[1]) is not bool:return None
  if any(not isinstance(active[i],str) or len(active[i])>limit for i,limit in ((0,32),(2,64))):return None
  if active[3] is not None and (not isinstance(active[3],str) or len(active[3])>32):return None
 return {'view':int(match[1]),**value}
def snapshots(serial):return [record for line in serial.splitlines() if (record:=snapshot(line)) is not None]
