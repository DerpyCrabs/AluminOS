"""Accounting and contamination checks for a bounded real ARM idle baseline."""
import re

def parse_stat(line):
    first=line.find('(');last=line.rfind(')')
    if first<1 or last<=first:raise ValueError('invalid proc stat command field')
    try:
        pid=int(line[:first].strip());fields=line[last+1:].split()
        if len(fields)<41 or pid<=0:raise ValueError('short proc stat')
        result={'pid':pid,'comm':line[first+1:last],'state':fields[0],
                'user_ticks':int(fields[11]),'system_ticks':int(fields[12]),
                'threads':int(fields[17]),'start_ticks':int(fields[19]),
                'rss_pages':int(fields[21]),'guest_ticks':int(fields[40])}
    except (ValueError,IndexError) as error:raise ValueError('invalid proc stat counters') from error
    if any(result[key]<0 for key in ('user_ticks','system_ticks','start_ticks','guest_ticks')):raise ValueError('negative CPU counter')
    return result

def cpu_delta(samples,ticks_per_second):
    if type(ticks_per_second) is not int or ticks_per_second<=0 or len(samples)<2:raise ValueError('clock/cpu samples missing')
    for before,after in zip(samples,samples[1:]):
        if after['monotonic_ns']<=before['monotonic_ns']:raise ValueError('wall clock regression')
        for kind in ('process','vcpu'):
            a,b=before[kind],after[kind]
            if (a['pid'],a['start_ticks'])!=(b['pid'],b['start_ticks']):raise ValueError('process/thread identity changed')
            if a['state'] in ('T','t','Z','X') or b['state'] in ('T','t','Z','X'):raise ValueError('stopped/exited measured thread')
            if any(b[key]<a[key] for key in ('user_ticks','system_ticks')):raise ValueError('CPU counter regression')
    wall=(samples[-1]['monotonic_ns']-samples[0]['monotonic_ns'])/1e9
    result={'wall_seconds':wall,'ticks_per_second':ticks_per_second,'max_sample_read_ns':max(row['read_span_ns'] for row in samples)}
    for kind in ('process','vcpu'):
        a,b=samples[0][kind],samples[-1][kind]
        # Linux guest time is already included in utime. Never add guest_ticks.
        seconds=((b['user_ticks']-a['user_ticks'])+(b['system_ticks']-a['system_ticks']))/ticks_per_second
        result[kind+'_cpu_seconds']=seconds;result[kind+'_cpu_percent']=seconds/wall*100
    return result

def bind_samples(samples,host,packets):
    """Bind parsed counters to raw /proc fields and the actual QMP vCPU thread."""
    process,thread=host.get('qemu_pid'),host.get('vcpu_tid')
    if any(type(pid) is not int or pid<=0 for pid in (process,thread)):raise ValueError('invalid owned process/thread identity')
    queries={p['host-command'].get('id') for p in packets if p.get('host-command',{}).get('execute')=='query-cpus-fast'}
    replies=[p['return'] for p in packets if p.get('id') in queries and 'return' in p]
    if len(queries)!=1 or len(replies)!=1 or not isinstance(replies[0],list) or len(replies[0])!=1:raise ValueError('one actual QMP vCPU query required')
    cpu=replies[0][0]
    if not isinstance(cpu,dict) or cpu.get('cpu-index')!=0 or cpu.get('thread-id')!=thread:raise ValueError('QMP vCPU identity differs from measurement')
    for sample in samples:
        for kind,pid in [('process',process),('vcpu',thread)]:
            raw=sample.get('raw_'+kind+'_stat')
            if not isinstance(raw,str):raise ValueError('raw proc stat missing')
            parsed=parse_stat(raw)
            if parsed!=sample.get(kind) or parsed['pid']!=pid:raise ValueError('CPU sample differs from raw owned process/thread')

def live_views(serial):
    serial=serial[:serial.rfind('\n')+1]
    live={}
    pattern=r'\bderp-native (launch view=(\d+) status=0 producer=1 app=(\d+) reopen=(?:false|true)|ready view=(\d+)(?=\s|$)|closed view=(\d+) result=Ok\(\(\)\))'
    for match in re.finditer(pattern,serial):
        if match[2]:
            view,app=int(match[2]),int(match[3])
            if view<3 or app<2 or view in live:raise ValueError('duplicate/invalid live native app')
            live[view]=False
        elif match[4]:
            view=int(match[4])
            if view not in live:raise ValueError('ready without live native app')
            live[view]=True
        else:
            view=int(match[5])
            if view not in live:raise ValueError('close without live native app')
            del live[view]
    return live

def quiet_interval(packets,start,end):
    if start>=end:raise ValueError('invalid idle measurement interval')
    if any(packet.get('event')=='STOP' for packet in packets):raise ValueError('guest paused during baseline')
    for packet in packets:
        if 'host-command' not in packet:continue
        stamp=packet.get('host_ns')
        if type(stamp) is not int:raise ValueError('untimed QMP command')
        if start<=stamp<=end:raise ValueError('QMP intervention inside measurement')

def _last(serial,pattern):
    serial=serial[:serial.rfind('\n')+1]
    records=list(re.finditer(pattern,serial))
    return tuple(map(int,records[-1].groups())) if records else None

def metrics(before,during):
    result={'exact_task_count_available':False,'exact_presentation_count_available':False}
    for name,pattern,quantum in [('service_poll',r'service-poll count=(\d+) network-total-ns=(\d+) input-total-ns=(\d+)',4096),('presentation',r'native-presentation count=(\d+) compose-total-ns=(\d+) scanout-total-ns=(\d+)',64)]:
        a,b=_last(before,pattern),_last(before+during,pattern)
        if b is None:
            result[name+'_marker_delta']=None;result[name+'_count_bounds']=[0,quantum-1]
        else:
            a=a or (0,0,0);delta=[y-x for x,y in zip(a,b)]
            if any(value<0 for value in delta):raise ValueError('native metric counter regression')
            result[name+'_marker_delta']=delta;result[name+'_count_bounds']=[max(0,delta[0]-(quantum-1)),delta[0]+quantum-1]
    composition=re.findall(r'surface-composition damage-rectangles=(\d+) scanout-copy-bytes=(\d+)',during)
    result['composition_presentations']=len(composition)
    result['logged_scanout_copy_bytes']=sum(int(record[1]) for record in composition)
    result['direct_presentations']=len(re.findall(r'surface-scanout direct=true',during))
    result['chrome_presentations']=len(re.findall(r'surface-chrome direct=true',during))
    return result

def network(before,during):
    pattern=r'DERP (\w+) (\S+) status=(\d+)(?=\s|$)'
    rows=re.findall(pattern,during)
    return {'http_headers_during':len(rows),'http_statuses':{str(status):sum(row[2]==status for row in rows) for status in sorted({row[2] for row in rows})},
            'sse_headers_before':len(re.findall(r'DERP GET /api/events/stream(?:\?\S*)? status=200(?=\s|$)',before)),
            'sse_headers_during':sum(row[0]=='GET' and row[1].split('?')[0]=='/api/events/stream' and row[2]=='200' for row in rows),
            'sse_body_bytes_available':False}

def tcp_owned(text,inodes,port):
    rows=[]
    for line in text.splitlines():
        fields=line.split()
        if len(fields)<10 or not fields[0].endswith(':') or not fields[9].isdigit():continue
        inode=int(fields[9])
        if inode not in inodes:continue
        try:
            remote_port=int(fields[2].rsplit(':',1)[1],16)
            if remote_port!=port:continue
            tx,rx=(int(value,16) for value in fields[4].split(':'))
            rows.append({'inode':inode,'remote_port':remote_port,'state':fields[3],'tx_queue':tx,'rx_queue':rx})
        except (ValueError,IndexError) as error:raise ValueError('invalid owned TCP record') from error
    return rows

def phases(result,packets,serial,requests,ticks):
    """Recalculate complete A/B/A2 from raw intervals, never a success flag alone."""
    if result.get('qemu_exit')!=0 or not result.get('quit_acknowledged'):raise ValueError('clean owned shutdown required')
    rows=result.get('phases',[])
    if len(rows)!=3:raise ValueError('three matched phases required')
    previous_end=0;identity=None
    for row,(label,views) in zip(rows,[('A1',[3]),('B',[3,4]),('A2',[3])]):
        if row.get('label')!=label or row.get('expected_views')!=views or row.get('complete') is not True:raise ValueError('phase order/window set mismatch')
        a,b=row['serial_start'],row['serial_end'];c,d=row['requests_start'],row['requests_end']
        if not (0<=a<=b<=len(serial) and 0<=c<=d<=len(requests)):raise ValueError('phase tail outside raw logs')
        if live_views(serial[:a])!={view:True for view in views} or live_views(serial[:b])!={view:True for view in views}:raise ValueError('wrong actual live app set')
        samples=row['samples'];cpu=cpu_delta(samples,ticks)
        if not 10<=cpu['wall_seconds']<=61 or samples[0]['monotonic_ns']<=previous_end:raise ValueError('unbounded/overlapping phase')
        if len(samples)<11:raise ValueError('insufficient periodic samples')
        current=tuple((samples[0][kind]['pid'],samples[0][kind]['start_ticks']) for kind in ('process','vcpu'))
        if identity is not None and current!=identity:raise ValueError('matched phases changed VM/thread')
        identity=current;previous_end=samples[-1]['monotonic_ns']
        quiet_interval(packets,samples[0]['monotonic_ns'],previous_end)
        if row['cpu']!=cpu or row['metrics']!=metrics(serial[:a],serial[a:b]) or row['network']!=network(requests[:c],requests[c:d]):raise ValueError('summary differs from raw measurement')
    return rows

def replay(directory):
    """Independent replay includes exact per-capture serial tails and native RGB."""
    import hashlib,importlib.util,json
    from pathlib import Path
    path=Path(directory);root=Path(__file__).resolve().parents[2]
    spec=importlib.util.spec_from_file_location('idle_mode',root/'tests/desktop-media/mode_oracle.py');mode=importlib.util.module_from_spec(spec);spec.loader.exec_module(mode)
    result=json.loads((path/'result.json').read_text());serial=(path/'serial.log').read_text(errors='replace');requests=(path/'https/requests.log').read_text()
    packets=[json.loads(line) for line in (path/'qmp.jsonl').read_text().splitlines()]
    host=json.loads((path/'host.json').read_text());rows=phases(result,packets,serial,requests,host['clock_ticks'])
    bind_samples([sample for row in rows for sample in row['samples']],host,packets)
    mode.quit_acknowledged(packets)
    inputs=json.loads((path/'inputs.json').read_text())
    for name,key in [('executed-helper.py','helper_sha256'),('executed-oracle.py','oracle_sha256')]:
        if hashlib.sha256((path/name).read_bytes()).hexdigest()!=inputs[key]:raise ValueError('executed helper/oracle changed')
    for name,digest in inputs['verifier_dependencies'].items():
        if hashlib.sha256((path/'executed-verifier'/name).read_bytes()).hexdigest()!=digest:raise ValueError('executed accounting changed')
    checks=result.get('usability',[])
    if [row['view'] for row in checks]!=[3,4,3]:raise ValueError('actual input in all phases required')
    for index,(check,phase) in enumerate(zip(checks,rows)):
        view=check['view'];previous=rows[index-1]['serial_end'] if index else 0
        for state in ('before','selected','restored'):
            record=check[state];end=record['serial_checked_end']
            if not previous<end<=phase['serial_start']:raise ValueError('input proof outside phase setup')
            prefix=serial[:end];w,h,rgb=mode.parse((path/record['capture']).read_bytes())
            if (w,h)!=(1024,768):raise ValueError('wrong captured output')
            overlay=[proof for proof in mode.shell.proofs(prefix,'overlay') if proof[0]==2]
            if not overlay or mode.shell.fingerprint(rgb,w,h,overlay[-1][4])!=(overlay[-1][1],overlay[-1][2]):raise ValueError('latest overlay differs from scanout')
            left,top,width,height=record['content']
            if not (0<=left<left+width<=w and 0<=top<top+height<=h):raise ValueError('content outside scanout')
            viewport=_last(prefix,rf'Shell viewport view={view} width=(\d+) height=(\d+)')
            if viewport!=(width,height):raise ValueError('actual Page viewport mismatch')
            body=b''.join(rgb[(y*w+left)*3:(y*w+left+width)*3] for y in range(top,top+height))
            if hashlib.sha256(body).hexdigest()!=record['body_sha256']:raise ValueError('content RGB changed')
            if state!='before':
                proofs=[proof for proof in mode.shell.proofs(prefix) if proof[0]==view]
                if not proofs:raise ValueError('missing target paint')
                proof=proofs[-1]
                if not record.get('native_body_verified') or not proof[3] or proof[2]<64 or not proof[4]:raise ValueError('unqualified body proof')
                if mode.shell.fingerprint(rgb,w,h,proof[4])!=(proof[1],proof[2]):raise ValueError('latest target body differs from scanout')
                if not any(p[0]==view for p in mode.shell.proofs(serial[previous:end])):raise ValueError('no fresh target paint after input')
            previous=end
        if check['selected']['body_sha256']==check['before']['body_sha256'] or check['restored']['body_sha256']!=check['before']['body_sha256']:raise ValueError('selection did not change/restore pixels')
        if any(check[state]['content']!=check['before']['content'] for state in ('selected','restored')):raise ValueError('selection geometry changed')
    if not mode.shell.retired(serial[:rows[2]['serial_start']],4):raise ValueError('second app not actually retired before A2')
    for row in rows:
        raw=[json.loads(line) for line in (path/f"{row['label']}-samples.jsonl").read_text().splitlines()]
        if raw!=row['samples']:raise ValueError('raw sample file differs from result')
    return {'measurement_acceptance':True,'phase_cpu_percent':[(r['label'],r['cpu']['process_cpu_percent'],r['cpu']['vcpu_cpu_percent']) for r in rows],'video_acceptance':False,'full_case_acceptance':False}

if __name__=='__main__':
    import json,sys
    print(json.dumps(replay(sys.argv[1]),indent=2))
