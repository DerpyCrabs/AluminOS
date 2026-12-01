"""USB device selection and relative-pointer testing for the normal system VM."""
import os
import time

HOTPLUG_CYCLES = 24

def hub_depth():
    value=os.environ.get('ALUMINOS_USB_HUBS','0')
    if value not in ('0','1','2','3','4','5'): raise ValueError('ALUMINOS_USB_HUBS must be 0..5')
    return int(value)

def controller_count():
    value=os.environ.get('ALUMINOS_USB_CONTROLLERS','1')
    if value not in ('1','2'):raise ValueError('ALUMINOS_USB_CONTROLLERS must be 1 or 2')
    if value=='2' and not enabled():raise ValueError('Multiple USB controllers require USB input')
    return int(value)

def primary_inputs():
    # The two-controller workload splits keyboard and pointer across owners.
    return 3-controller_count()

def pointer_port():
    return '2'+'.1'*hub_depth()

def pointer_model():
    value=os.environ.get('ALUMINOS_USB_POINTER','mouse')
    if value=='wacom': return 'usb-wacom-tablet'
    if value not in ('mouse','tablet'):
        raise ValueError('ALUMINOS_USB_POINTER must be mouse, tablet or wacom')
    return 'usb-'+value


def relative_pointer():
    return pointer_model()=='usb-mouse'


def pointer_button(qmp,button,down,deadline,progress):
    before=progress() or ''
    qmp.call('input-send-event',{'events':[{'type':'btn','data':{'button':button,'down':down}}]})
    if pointer_model()!='usb-wacom-tablet' or button!='left': return
    # PenPartner stores the latest state, not a queue of edges. Wait for the
    # guest to consume this contact before publishing its opposite edge.
    marker=f'USB pen pressure={32767 if down else 0} eraser=false'
    stage=min(deadline,time.monotonic()+5)
    while time.monotonic()<stage:
        if marker in progress()[len(before):]: return
        time.sleep(.01)
    raise TimeoutError('Wacom contact was not consumed: '+marker)


def enabled():
    value = os.environ.get('ALUMINOS_USB_INPUT', '0')
    if value not in ('0', '1'):
        raise ValueError('ALUMINOS_USB_INPUT must be 0 or 1')
    return value == '1'


def usb_speed():
    value=os.environ.get('ALUMINOS_USB_SPEED','super')
    if value not in ('high','super'):raise ValueError('ALUMINOS_USB_SPEED must be high or super')
    return value


def network_enabled():
    value=os.environ.get('ALUMINOS_USB_NETWORK','0')
    if value not in ('0','1'):raise ValueError('ALUMINOS_USB_NETWORK must be 0 or 1')
    if value=='1' and not enabled():raise ValueError('USB network requires ALUMINOS_USB_INPUT=1')
    return value=='1'


NETWORK_MODULE=('    module_path: boot():/usb-network-selection\n'
                '    module_string: aluminos-usb-network-v1\n')

def network_mode():
    value=os.environ.get('ALUMINOS_USB_NETWORK_MODE','auto')
    if value not in ('auto','cdc','rndis'):raise ValueError('ALUMINOS_USB_NETWORK_MODE must be auto, cdc or rndis')
    if value!='auto' and not network_enabled():raise ValueError('USB network mode requires USB network')
    return value

def stage_network_selection(esp, mode=None):
    if mode is None: mode=network_mode()
    if mode=='auto':return
    config=esp/'limine.conf';text=config.read_text()
    path=esp/'usb-network-selection'
    if path.exists() or 'usb-network-selection' in text or 'aluminos-usb-network-v1' in text:
        raise ValueError('USB network selection already installed')
    path.write_bytes((mode+'\n').encode());config.write_text(text+NETWORK_MODULE)


def audio_enabled():
    value=os.environ.get('ALUMINOS_USB_AUDIO','0')
    if value not in ('0','1'):raise ValueError('ALUMINOS_USB_AUDIO must be 0 or 1')
    if value=='1' and not enabled():raise ValueError('USB audio requires ALUMINOS_USB_INPUT=1')
    return value=='1'


def audio_arguments(directory):
    if not audio_enabled():return []
    from pathlib import Path
    path=Path(directory).resolve()/'usb-audio.wav'
    if ',' in str(path):raise ValueError('USB audio capture path contains a QEMU option separator')
    return ['-audiodev',f'wav,id=usb-audio-backend,timer-period=1000,path={path},out.frequency=48000,out.channels=2,out.format=s16',
            '-device','usb-audio,id=usb-audio,bus=usb.0,port=5,audiodev=usb-audio-backend,buffer=6144']


def arguments(relative=False):
    network=network_enabled();audio=audio_enabled();network_mode();controllers=controller_count()
    if enabled():
        devices=['-device', 'qemu-xhci,id=usb,p2='+('6' if composite_enabled() else ('5' if audio else '4'))+',p3='+('0' if usb_speed()=='high' else '4')]
        if controllers==2:devices+=['-device','qemu-xhci,id=usbkeys,p2=1,p3=0']
        devices+=['-device','usb-kbd,id=usb-keyboard,bus='+('usbkeys.0' if controllers==2 else 'usb.0')+',port=1']
        for depth in range(hub_depth()):
            devices+=['-device',f'usb-hub,id=usb-hub{depth},bus=usb.0,port='+('2'+'.1'*depth)]
        if network:devices+=['-netdev','user,id=usbnet0','-device','usb-net,id=usb-network,bus=usb.0,port=4,netdev=usbnet0,mac=52:54:00:12:34:57']
        return devices+['-device',pointer_model()+',id=usb-pointer,bus=usb.0,port='+pointer_port()]
    return ['-device', 'virtio-keyboard-pci,disable-legacy=on,disable-modern=off',
            '-device', ('virtio-mouse-pci' if relative else 'virtio-tablet-pci')+',disable-legacy=on,disable-modern=off']


def move(qmp, x, y, width, height):
    if not relative_pointer():
        qmp.call('input-send-event',{'events':[
            {'type':'abs','data':{'axis':'x','value':round(x*32767/(width-1))}},
            {'type':'abs','data':{'axis':'y','value':round(y*32767/(height-1))}}]})
        return
    # Establish position by reaching the desktop's top-left clamp. HID reports
    # carry signed 8-bit deltas, so pace bounded motions instead of overflowing
    # QEMU's finite input queue. The subsequent pixel oracle confirms delivery.
    for dx, dy in [(-width, -height), (x, y)]:
        while dx or dy:
            sx = max(-100, min(100, dx)); sy = max(-100, min(100, dy))
            qmp.call('input-send-event', {'events': [
                {'type': 'rel', 'data': {'axis': 'x', 'value': sx}},
                {'type': 'rel', 'data': {'axis': 'y', 'value': sy}}]})
            dx -= sx; dy -= sy
            time.sleep(.012)


def capture_state(qmp,directory):
    """Read-only controller evidence before the runner terminates a failed VM."""
    import json,re
    result={}
    # Collect CPU evidence independently: unsupported monitor diagnostics must
    # not discard the controller/event-ring evidence below.
    try:
        result['cpu_registers']=qmp.call('human-monitor-command',{'command-line':'info registers -a'})
    except Exception as error: result['cpu_capture_error']=str(error)
    try:
        result['usb']=qmp.call('human-monitor-command',{'command-line':'info usb'})
        result['pci']=qmp.call('query-pci')
        def devices(buses):
            for bus in buses:
                for device in bus['devices']:
                    yield device
                    if 'pci_bridge' in device: yield from devices([{'devices':device['pci_bridge'].get('devices',[])}])
        for device in devices(result['pci']):
            if device['id'].get('vendor')!=0x1b36 or device['id'].get('device')!=0x000d: continue
            base=next(r['address'] for r in device['regions'] if r['bar']==0)
            def read(name,address,count):
                value=qmp.call('human-monitor-command',{'command-line':f'xp /{count}wx 0x{address:x}'})
                result[name]=value
                return [int(v,16) for v in re.findall(r'0x([0-9a-fA-F]+)',value)]
            read('operational',base+0x40,16)
            read('ports',base+0x440,32)
            regs=read('interrupter',base+0x1020,8)
            if len(regs)==8:
                dequeue=((regs[7]<<32)|regs[6])&~15
                read('dequeue_events',dequeue,16)
                segment=read('segment_table',(regs[5]<<32)|regs[4],4)
                if len(segment)==4: read('event_ring',(segment[1]<<32)|segment[0],1024)
    except Exception as error: result['capture_error']=str(error)
    (directory/'usb-failure-state.json').write_text(json.dumps(result,indent=2)+'\n')


def storage_topology_counts():
    if not storage_enabled():return 0,0
    return (1,0) if storage_cancel_enabled() else (2,2)


def network_reconnect(qmp,progress,deadline,directory):
    """Reattach the NIC before subsequent nonce-bound HTTPS interactions."""
    if not network_enabled():return None
    import re,json
    fixture=directory/'https';nonce=(fixture/'https-nonce').read_text().strip()
    started=fixture/'usb-network-started.json';completed=fixture/'usb-network-complete.json'
    if completed.exists():raise ValueError('USB stream completion predates fault injection')
    stage=min(deadline,time.monotonic()+10)
    while time.monotonic()<stage:
        progress()
        if started.exists():
            receipt=json.loads(started.read_text())
            if receipt=={'nonce':nonce,'bytes':2621440,'prefix':4096}:break
            raise ValueError('USB stream start receipt mismatch')
        time.sleep(.01)
    else:raise TimeoutError('USB HTTPS stream did not become active')
    receipts=[]
    for cycle in range(3):
        before=progress()
        counts=re.findall(r'USB topology connected=(\d+) disconnected=(\d+)',before)
        if not counts:raise ValueError('USB topology missing before NIC removal')
        connected,disconnected=map(int,counts[-1])
        qmp.call('device_del',{'id':'usb-network'})
        stage=min(deadline,time.monotonic()+5)
        while time.monotonic()<stage:
            if f'USB topology connected={connected} disconnected={disconnected+1}' in progress()[len(before):]:break
            time.sleep(.01)
        else:
            capture_state(qmp,directory);raise TimeoutError('USB NIC removal was not observed')
        removed=progress()
        qmp.call('device_add',{'driver':'usb-net','id':'usb-network','bus':'usb.0','port':'4','netdev':'usbnet0','mac':'52:54:00:12:34:57'})
        stage=min(deadline,time.monotonic()+5)
        while time.monotonic()<stage:
            after=progress()[len(removed):]
            if f'USB topology connected={connected+1} disconnected={disconnected+1}' in after and 'USB network client published' in after:break
            time.sleep(.01)
        else:
            capture_state(qmp,directory);raise TimeoutError('USB NIC replacement was not published')
        receipts.append({'cycle':cycle+1,'connected':connected+1,'disconnected':disconnected+1})
    if completed.exists():raise ValueError('USB stream completed before release')
    (fixture/'usb-network-release').write_text(nonce+'\n')
    stage=min(deadline,time.monotonic()+15)
    while time.monotonic()<stage:
        progress()
        if completed.exists():
            receipt=json.loads(completed.read_text())
            if receipt!={'nonce':nonce,'verified':True,'bytes':2621440}:raise ValueError('USB HTTPS stream content mismatch')
            break
        time.sleep(.01)
    else:
        capture_state(qmp,directory);raise TimeoutError('USB HTTPS stream did not recover after NIC replacement')
    result={'reattached':True,'active_https_verified':True,'bytes':2621440,'cycles':receipts,'scope':'NIC replacement during an unfinished HTTPS response; guest compares every byte before nonce-bound acknowledgment'}
    (directory/'usb-network-reconnect.json').write_text(json.dumps(result,indent=2)+'\n')
    return result


def hotplug(qmp, progress, deadline, directory=None):
    devices=qmp.call('query-mice')
    expected={'usb-mouse':'QEMU HID Mouse','usb-tablet':'QEMU HID Tablet','usb-wacom-tablet':'QEMU PenPartner tablet'}[pointer_model()]
    if not any(d.get('current') and d.get('name')==expected and d.get('absolute')==(not relative_pointer()) for d in devices):
        raise ValueError('active QEMU pointer does not match requested '+pointer_model())
    topology=None
    if hub_depth():
        topology=qmp.call('human-monitor-command',{'command-line':'info usb'})
        for ident,port in [('usb-pointer',pointer_port())]+[(f'usb-hub{i}','2'+'.1'*i) for i in range(hub_depth())]:
            if not any(f'Port {port},' in line and f'ID: {ident}' in line for line in topology.splitlines()):
                raise ValueError('QEMU USB topology does not contain '+ident+' at '+port)
    if directory is not None:
        import json
        (directory/'usb-pointer-model.json').write_text(json.dumps({'model':pointer_model(),'devices':devices,'hub_depth':hub_depth(),'topology':topology},indent=2)+'\n')
    # Repeated immediate reattachment exercises event-ring interrupt rearming
    # as well as slot reuse; a single successful enumeration can hide a race.
    storage_connected,storage_disconnected=storage_topology_counts()
    initial=primary_inputs()+hub_depth()+storage_connected+int(network_enabled())+int(audio_enabled())
    for cycle in range(1,HOTPLUG_CYCLES+1):
        before = progress()
        qmp.call('device_del', {'id': 'usb-pointer'})
        stage_deadline=min(deadline,time.monotonic()+5)
        while time.monotonic() < stage_deadline:
            text = progress()
            if f'USB topology connected={initial+cycle-1} disconnected={cycle+storage_disconnected}' in text[len(before):]: break
            time.sleep(.01)
        else:
            if directory is not None: capture_state(qmp,directory)
            raise TimeoutError('USB pointer disconnect was not observed by the guest')
        qmp.call('device_add', {'driver': pointer_model(), 'id': 'usb-pointer', 'bus': 'usb.0', 'port': pointer_port()})
        stage_deadline=min(deadline,time.monotonic()+5)
        while time.monotonic() < stage_deadline:
            text = progress()
            if f'USB topology connected={initial+cycle} disconnected={cycle+storage_disconnected}' in text: break
            time.sleep(.01)
        else:
            if directory is not None: capture_state(qmp,directory)
            raise TimeoutError('USB pointer reconnect was not observed by the guest')
    if hub_depth(): hotplug_branches(qmp,progress,deadline,directory)


def hotplug_branches(qmp,progress,deadline,directory=None):
    depth=hub_depth()
    if depth==0: return
    storage_connected,storage_disconnected=storage_topology_counts()
    connected=primary_inputs()+depth+storage_connected+int(network_enabled())+int(audio_enabled())+HOTPLUG_CYCLES;disconnected=HOTPLUG_CYCLES+storage_disconnected;branch=depth+1
    def wait_counts(before):
        marker=f'USB topology connected={connected} disconnected={disconnected}'
        stage=min(deadline,time.monotonic()+5)
        while time.monotonic()<stage:
            if marker in progress()[len(before):]: return
            time.sleep(.01)
        if directory is not None: capture_state(qmp,directory)
        raise TimeoutError('USB hub branch transition was not observed: '+marker)
    for _ in range(3):
        before=progress();qmp.call('device_del',{'id':'usb-hub0'})
        disconnected+=branch;wait_counts(before)
        before=progress()
        for level in range(depth):
            qmp.call('device_add',{'driver':'usb-hub','id':f'usb-hub{level}','bus':'usb.0','port':'2'+'.1'*level})
        qmp.call('device_add',{'driver':pointer_model(),'id':'usb-pointer','bus':'usb.0','port':pointer_port()})
        connected+=branch;wait_counts(before)
    if directory is not None:
        import json
        (directory/'usb-hub-hotplug.json').write_text(json.dumps({'verified':True,'cycles':3,'depth':depth,'devices_per_branch':branch,'connected':connected,'disconnected':disconnected},indent=2)+'\n')


class RelativeQMP:
    """Run existing pixel-targeted interaction checks through a USB mouse.

    Absolute test coordinates are converted to relative motion at the QMP
    boundary; the guest receives only real USB HID reports. Keep a transcript
    of conversion alongside the original QMP evidence.
    """
    def __init__(self, qmp, directory):
        self.qmp, self.directory = qmp, directory
        self.size = None
        self.position = [0, 0]

    @property
    def deleted_devices(self):return self.qmp.deleted_devices

    def close(self):
        return self.qmp.close()

    def call(self, command, arguments=None):
        import json
        if command != 'input-send-event':
            return self.qmp.call(command, arguments)
        keys = [e for e in arguments['events'] if e['type'] == 'key']
        if keys and {e['data']['down'] for e in keys} == {False, True}:
            for event in arguments['events']:
                self.qmp.call(command, dict(arguments, events=[event]))
                time.sleep(.012)
            return {}
        if not any(e['type'] == 'abs' for e in arguments['events']):
            return self.qmp.call(command, arguments)
        if self.size is None:
            import re
            serial = self.directory/'serial.log'
            text = serial.read_text() if serial.exists() else ''
            outputs = re.findall(r'gpu-output index=\d+ x=(\d+) y=(\d+) width=(\d+) height=(\d+)', text)
            if outputs:
                rectangles = [tuple(map(int, row)) for row in outputs]
                width = max(x+w for x,y,w,h in rectangles)
                height = max(y+h for x,y,w,h in rectangles)
            else:
                path = self.directory/'usb-pointer-calibration.ppm'
                self.qmp.call('screendump', {'filename': str(path)})
                from oracle import parse_ppm
                width, height, _ = parse_ppm(path.read_bytes())
            self.size = (width, height)
            move(self.qmp, 0, 0, width, height)
        events = []
        for event in arguments['events']:
            if event['type'] != 'abs':
                events.append(event)
                continue
            data = event['data']; axis = 0 if data['axis'] == 'x' else 1
            target = round(data['value']*(self.size[axis]-1)/32767)
            events.append({'type': 'rel', 'data': {'axis': data['axis'], 'value': target-self.position[axis]}})
            self.position[axis] = target
        with (self.directory/'usb-relative-input.jsonl').open('a') as stream:
            stream.write(json.dumps({'requested': arguments['events'], 'sent': events})+'\n')
        # Reach the target before button edges: QEMU emits bounded HID reports,
        # so a large combined move+press would press at an intermediate point.
        motion = [e for e in events if e['type'] == 'rel']
        if any(abs(e['data']['value']) > 100 for e in motion):
            remaining = {e['data']['axis']: e['data']['value'] for e in motion}
            while any(remaining.values()):
                batch = []
                for axis, value in remaining.items():
                    step = max(-100, min(100, value))
                    batch.append({'type':'rel','data':{'axis':axis,'value':step}})
                    remaining[axis] -= step
                self.qmp.call(command, dict(arguments, events=batch))
                time.sleep(.012)
            events = [e for e in events if e['type'] != 'rel']
            if not events: return {}
        return self.qmp.call(command, dict(arguments, events=events))


def verify_scroll(qmp, capture, directory, deadline, progress):
    from system_interaction import button_center, COLORS
    transitions=[]
    for index,(button,direction) in enumerate([('wheel-down',-1),('wheel-up',1),('wheel-down',-1)]):
        before = button_center(capture(), COLORS[2])
        for down in (True, False):
            qmp.call('input-send-event', {'events': [
                {'type': 'btn', 'data': {'button': button, 'down': down}}]})
        while time.monotonic() < deadline:
            progress()
            image = capture()
            try: after = button_center(image, COLORS[2])
            except ValueError:
                time.sleep(.02)
                continue
            if (after[1]-before[1])*direction > 4:
                width, height, pixels = image
                (directory/f'usb-scroll-{index}.ppm').write_bytes(f'P6\n{width} {height}\n255\n'.encode()+pixels)
                transitions.append({'button':button,'before':before,'after':after})
                break
            time.sleep(.02)
        else: raise TimeoutError('USB wheel did not scroll the rendered document: '+button)
    return {'verified':True,'transitions':transitions}


def verify_leds(qmp, directory, deadline, progress):
    """Ordinary lock keys must finish their USB output control transfers."""
    import json
    transitions=[]
    for key,led in [('num_lock','NumLock'),('caps_lock','CapsLock'),('scroll_lock','ScrollLock')]:
        for enabled in (True,False):
            before=progress()
            for down in (True,False):
                qmp.call('input-send-event',{'events':[{'type':'key','data':{'down':down,'key':{'type':'qcode','data':key}}}]})
                time.sleep(.012)
            marker=f'USB LED led={led} enabled={str(enabled).lower()} completed'
            step_deadline=min(deadline,time.monotonic()+5)
            while time.monotonic()<step_deadline:
                if marker in progress()[len(before):]: break
                time.sleep(.01)
            else: raise TimeoutError('USB keyboard output report did not complete: '+marker)
            transitions.append({'led':led,'enabled':enabled})
    result={'verified':True,'transitions':transitions,'scope':'Lock-key routing and successful USB SET_REPORT status completions'}
    (directory/'usb-leds.json').write_text(json.dumps(result,indent=2)+'\n')
    return result


def verify_pen(qmp,directory,deadline,progress):
    if pointer_model()!='usb-wacom-tablet': return None
    import json
    qmp.call('input-send-event',{'events':[
        {'type':'abs','data':{'axis':'x','value':32700}},
        {'type':'abs','data':{'axis':'y','value':32700}}]})
    states=[]
    for down in (True,False):
        before=progress()
        qmp.call('input-send-event',{'events':[{'type':'btn','data':{'button':'middle','down':down}}]})
        pressure=32767 if down else 0
        marker=f'USB pen pressure={pressure} eraser={str(down).lower()}'
        stage=min(deadline,time.monotonic()+5)
        while time.monotonic()<stage:
            if marker in progress()[len(before):]: break
            time.sleep(.01)
        else: raise TimeoutError('Wacom pen state was not delivered: '+marker)
        states.append({'pressure':pressure,'eraser':down})
    result={'verified':True,'states':states,'scope':'QEMU two-level pressure and eraser delivered to shared input; no DOM stylus claim'}
    (directory/'usb-pen.json').write_text(json.dumps(result,indent=2)+'\n')
    return result


def type_text(qmp, directory, nonce, deadline, progress, capture=None):
    import json
    from system_interaction import button_center
    if capture is not None:
        image = capture(); x,y = button_center(image, (153,91,35))
        move(qmp,x,y,image[0],image[1])
        for down in (True,False):
            pointer_button(qmp,'left',down,deadline,progress)
            time.sleep(.012)
    if capture is None:
        for down in (True,False):
            qmp.call('input-send-event', {'events':[{'type':'key','data':{'down':down,'key':{'type':'qcode','data':'tab'}}}]})
            time.sleep(.012)
    focus=directory/'https/system-runner-focus.json'
    focus_deadline=min(deadline,time.monotonic()+10)
    while time.monotonic()<focus_deadline:
        progress()
        if focus.exists() and json.loads(focus.read_text())=={'nonce':nonce}: break
        if capture is not None: capture()
        time.sleep(.03)
    else: raise TimeoutError('USB interaction did not focus the document editor')
    deadline=min(deadline,time.monotonic()+10)
    for key in ('u','s','b'):
        for down in (True,False):
            qmp.call('input-send-event', {'events':[{'type':'key','data':{'down':down,'key':{'type':'qcode','data':key}}}]})
            time.sleep(.012)
    result = directory/'https/system-runner-text.json'
    while time.monotonic()<deadline:
        progress()
        if capture is not None: capture()
        if result.exists() and json.loads(result.read_text()) == {'nonce':nonce,'value':'usb'}:
            if capture is not None:
                image=capture()
                try: button_center(image,(35,137,153))
                except ValueError:
                    time.sleep(.02)
                    continue
                width,height,pixels=image
                (directory/'usb-typing.ppm').write_bytes(f'P6\n{width} {height}\n255\n'.encode()+pixels)
            receipt={'verified':True,'value':'usb','https':True,'pixels':capture is not None}
            (directory/'usb-typing.json').write_text(json.dumps(receipt)+'\n')
            return receipt
        time.sleep(.02)
    raise TimeoutError('USB keyboard did not populate the real document editor')


def storage_enabled():
    value=os.environ.get('ALUMINOS_USB_STORAGE','0')
    if value not in ('0','1'): raise ValueError('ALUMINOS_USB_STORAGE must be 0 or 1')
    if value=='1' and not enabled(): raise ValueError('USB storage requires ALUMINOS_USB_INPUT=1')
    return value=='1'


def storage_model():
    value=os.environ.get('ALUMINOS_USB_STORAGE_MODEL','bot')
    if value not in ('bot','uas'):raise ValueError('ALUMINOS_USB_STORAGE_MODEL must be bot or uas')
    return 'usb-'+value


def storage_fixture():
    data=bytearray((sector*29+i*7+13)%251 for sector in range(128) for i in range(512))
    magic=b'ALUMINOS USB DISPOSABLE STORAGE TEST v1\n'
    data[:len(magic)]=magic
    return data


def storage_cancel_enabled():
    value=os.environ.get('ALUMINOS_USB_STORAGE_CANCEL','0')
    if value not in ('0','1'):raise ValueError('ALUMINOS_USB_STORAGE_CANCEL must be 0 or 1')
    if value=='1' and not storage_enabled():raise ValueError('USB cancellation requires USB storage')
    return value=='1'


def prepare_storage_shutdown(qmp,progress,deadline,directory):
    """Start the ordinary independent reader immediately before system shutdown."""
    if not storage_cancel_enabled():return
    import json,re
    before=progress()
    if 'USB storage directory ready' not in before or 'USB storage consumer result=' in before:
        raise RuntimeError('USB cancellation requires fresh published clients')
    # One block remains pending long enough to observe, while explicit endpoint
    # cancellation can finish within its unchanged one-second command fence.
    qmp.call('block_set_io_throttle',{'device':'usb-lun0','bps':0,'bps_rd':512,'bps_wr':0,'iops':0,'iops_rd':0,'iops_wr':0})
    for down,keys in [(True,['ctrl','alt','f8']),(False,['f8','alt','ctrl'])]:
        for key in keys:
            qmp.call('input-send-event',{'events':[{'type':'key','data':{'down':down,'key':{'type':'qcode','data':key}}}]})
            time.sleep(.02)
    while time.monotonic()<deadline:
        text=progress()[len(before):]
        if 'USB storage consumer result=' in text or 'USB storage diagnostic result=' in text or 'USB bulk recovery' in text:
            raise RuntimeError('USB consumer finished before shutdown cancellation')
        # HS UAS does not submit data until Read Ready arrives. Under backend
        # read throttling, its live read waits on status; SS submits both pipes.
        pending='5 bytes=268' if storage_model()=='usb-uas' and usb_speed()=='high' else ('7 bytes=512' if storage_model()=='usb-uas' else '3 bytes=512')
        if re.search(r'USB bulk pending slot=\d+ endpoint='+pending,text):
            (directory/'usb-storage-cancel-pending.json').write_text(json.dumps({'pending_read':True})+'\n')
            return
        time.sleep(.005)
    raise RuntimeError('USB pending consumer was not observed before shutdown')


def verify_storage_cancel(directory):
    import json,re
    text=(directory/'serial.log').read_text()
    if json.loads((directory/'usb-storage-cancel-pending.json').read_text())!={'pending_read':True}:
        raise RuntimeError('USB cancellation pending evidence missing')
    matches=list(re.finditer(r'USB storage consumer result=FAIL home=(\d+) joined=1 luns=0 cancelled=true',text))
    markers=['USB bulk pending','system-shutdown requested','USB storage consumer result=',
             'usb-shutdown completed','USB service joined=1 result=PASS','system-shutdown completed']
    positions=[text.find(marker) for marker in markers]
    if len(matches)!=1 or int(matches[0][1])>=64 or text.count('USB storage consumer result=')!=1 or min(positions)<0 or positions!=sorted(set(positions)):
        raise RuntimeError('USB pending consumer cancellation/join order was not verified')
    cancelled=text.count('USB storage request cancelled')
    if cancelled>1 or (cancelled and not positions[1]<text.index('USB storage request cancelled')<positions[3]):
        raise RuntimeError('USB request cancellation occurred outside shutdown')
    if 'USB storage diagnostic result=' in text or ('USB bulk recovery' in text and cancelled!=1):
        raise RuntimeError('USB consumer timed out or completed instead of shutdown cancellation')
    for lun in range(2):
        if (directory/f'usb-lun{lun}.raw').read_bytes()!=storage_fixture():
            raise RuntimeError('USB cancellation changed a read-only fixture')
    result={'verified':True,'pending_read':True,'consumer_cancelled':True,'consumer_joined':True,'full_images_verified':True}
    (directory/'usb-storage.json').write_text(json.dumps(result,indent=2)+'\n')
    return result


def storage_arguments(directory):
    storage_cancel_enabled()
    if not storage_enabled(): return []
    args=['-device',storage_model()+',id=usb-disk,bus=usb.0,port=3']
    for lun,block in enumerate((512,4096)):
        path=directory/f'usb-lun{lun}.raw'
        if path.exists(): raise RuntimeError('USB fixture already exists; retain previous evidence')
        path.write_bytes(storage_fixture())
        args+=['-drive',f'if=none,id=usb-lun{lun},format=raw,file={path},cache=writeback',
               '-device',f'scsi-hd,drive=usb-lun{lun},bus=usb-disk.0,lun={lun},logical_block_size={block},physical_block_size={block}']
    return args


def verify_storage_consumer(text):
    import re
    matches=re.findall(r'USB storage consumer result=PASS home=(\d+) joined=1 luns=2',text)
    if len(matches)!=1 or int(matches[0])>=64:
        raise RuntimeError('USB storage independent consumer/join evidence missing')
    return {'verified':True,'home':int(matches[0]),'joined':1,'luns':2}

def controllers_stopped(text):
    return text.count("usb-shutdown completed")==controller_count()

def verify_service(text, http=False):
    import re
    starts=re.findall(r'USB service started home=(\d+)',text)
    joins=re.findall(r'USB service joined=1 result=(\w+)',text)
    if not starts or any(int(home)>=64 for home in starts) or joins!=['PASS']*len(starts):
        raise RuntimeError('USB owner service startup/join was not verified')
    if len(starts)!=controller_count():
        raise RuntimeError('USB controller owner count mismatch')
    if text.count('usb-shutdown completed')!=len(starts):
        raise RuntimeError('USB owner service/controller shutdown mismatch')
    if text.rfind('USB service joined')<text.rfind('usb-shutdown completed'):
        raise RuntimeError('USB owner service joined before controller shutdown')
    if audio_enabled() and len(re.findall(r'USB audio client published device=',text))!=1:
        raise RuntimeError('USB audio PCM publication was not verified')
    if http and network_enabled() and len(re.findall(r'HTTP network transport=usb home=\d+',text))!=1:
        raise RuntimeError('HTTP worker did not select USB Ethernet')
    if http and network_enabled() and network_mode()!='auto':
        modes=re.findall(r'USB network client published device=[^\n]+ mode=(\w+)',text)
        if modes!=[network_mode()]*4:
            raise RuntimeError('USB network protocol selection/reconnect was not verified')
    if http:
        registered=list(re.finditer(r'USB owners registered count=(\d+)',text))
        workers=list(re.finditer(r'HTTP worker job published home=(\d+)',text))
        if len(registered)!=1 or len(workers)!=1 or int(registered[0][1])!=len(starts) or registered[0].start()>=workers[0].start():
            raise RuntimeError('HTTP worker was not published after USB owner registration')
    return {'verified':True,'owners':len(starts),'joined':len(joins),'homes':[int(home) for home in starts]}

def exercise_storage(qmp,progress,deadline,directory):
    if not storage_enabled(): return
    if storage_cancel_enabled():return
    if 'USB storage directory ready' not in progress():raise RuntimeError('USB storage was not published')
    import json
    for down,keys in [(True,['ctrl','alt','f8']),(False,['f8','alt','ctrl'])]:
        for key in keys:
            qmp.call('input-send-event',{'events':[{'type':'key','data':{'down':down,'key':{'type':'qcode','data':key}}}]})
            time.sleep(.02)
    while time.monotonic()<deadline:
        text=progress()
        if 'USB storage diagnostic result=FAIL' in text: raise RuntimeError('USB storage guest diagnostic failed')
        if 'USB storage diagnostic result=PASS luns=2 cycles=8' in text:
            (directory/'usb-storage-consumer.json').write_text(json.dumps(verify_storage_consumer(text))+'\n')
            (directory/'usb-storage-guest.json').write_text(json.dumps({'verified':True,'luns':2,'cycles':8})+'\n')
            recover_storage_timeout(qmp,progress,deadline,directory)
            remove_storage_during_read(qmp,progress,deadline,directory)
            reconnect_storage(qmp,progress,deadline,directory)
            remove_storage_during_write(qmp,progress,deadline,directory)
            return
        time.sleep(.01)
    raise RuntimeError('USB storage guest diagnostic timed out')


def verify_storage(directory):
    if not storage_enabled(): return None
    if storage_cancel_enabled():return verify_storage_cancel(directory)
    import json
    result=json.loads((directory/'usb-storage-guest.json').read_text())
    if result!={'verified':True,'luns':2,'cycles':8}: raise RuntimeError('invalid USB storage guest evidence')
    for lun in range(2):
        expected=storage_fixture()
        expected[7*512:15*512]=bytes((lun*31+7*17+i*7)%251 for i in range(4096))
        actual=(directory/f'usb-lun{lun}.raw').read_bytes()
        if len(actual)!=len(expected):raise RuntimeError(f'USB LUN {lun} size mismatch')
        for i,(got,old) in enumerate(zip(actual,expected)):
            # An interrupted, unflushed write has no durability guarantee.
            # Only the explicitly submitted range may contain new bytes.
            new=(9*17+(i-32*512)*7)%251 if lun==0 and 32*512<=i<40*512 else old
            if got not in (old,new):raise RuntimeError(f'USB LUN {lun} data/guard mismatch at {i}')
    removal=json.loads((directory/'usb-storage-removal.json').read_text())
    if not removal.get('verified') or not removal.get('pending_observed'): raise RuntimeError('USB removal evidence missing')
    reconnect=json.loads((directory/'usb-storage-reconnect.json').read_text())
    if not reconnect.get('verified') or not reconnect.get('old_clients_retired'): raise RuntimeError('USB reconnect evidence missing')
    writing=json.loads((directory/'usb-storage-write-removal.json').read_text())
    if not writing.get('verified') or not writing.get('pending_status_observed'):raise RuntimeError('USB write removal evidence missing')
    recovery=json.loads((directory/'usb-storage-recovery.json').read_text())
    if not recovery.get('verified') or not recovery.get('dma_quiesced') or not recovery.get(storage_model().removeprefix('usb-')+'_reset'):raise RuntimeError('USB timeout recovery evidence missing')
    result['timeout_recovery_verified']=True
    result['removal_during_write_verified']=True
    result['interrupted_write_durability']='unknown; submitted range may contain old or new bytes'
    result['reconnect_verified']=True
    result['removal_during_read_verified']=True
    result['full_images_verified']=True
    (directory/'usb-storage.json').write_text(json.dumps(result,indent=2)+'\n')
    return result


def remove_storage_during_read(qmp,progress,deadline,directory):
    import json
    topology=qmp.call('human-monitor-command',{'command-line':'info usb'})
    speed=480 if usb_speed()=='high' else 5000
    if not any('ID: usb-disk' in line and f'Speed {speed} Mb/s' in line for line in topology.splitlines()):
        raise RuntimeError('actual USB disk speed does not match '+usb_speed())
    (directory/'usb-storage-model.json').write_text(json.dumps({'topology':topology,'model':storage_model(),'speed_mbps':speed})+'\n')
    for lun in range(2):
        qmp.call('block_set_io_throttle',{'device':f'usb-lun{lun}','bps':0,'bps_rd':512,'bps_wr':0,'iops':0,'iops_rd':0,'iops_wr':0})
    before=len(progress())
    for down,keys in [(True,['ctrl','alt','f9']),(False,['f9','alt','ctrl'])]:
        for key in keys:
            qmp.call('input-send-event',{'events':[{'type':'key','data':{'down':down,'key':{'type':'qcode','data':key}}}]})
            time.sleep(.02)
    while time.monotonic()<deadline:
        text=progress()[before:]
        if 'USB storage read-watch started' in text and 'USB bulk pending' in text:break
        if 'USB storage read-watch rejected' in text or 'USB storage read-watch ended' in text:raise RuntimeError('read-watch failed before unplug')
        time.sleep(.005)
    else:raise RuntimeError('no pending native USB read observed')
    # Disconnect the cable while I/O is live. Keep the QEMU SCSI children
    # alive until USB packets retire; destroying them first crashes QEMU UAS.
    qmp.call('qom-set',{'path':'/machine/peripheral/usb-disk','property':'attached','value':False})
    connected=primary_inputs()+1+hub_depth()+int(network_enabled())+int(audio_enabled())
    while time.monotonic()<deadline:
        text=progress()[before:]
        if 'USB storage read-watch ended result=Err(Device)' in text and f'USB topology connected={connected} disconnected=1' in text:break
        time.sleep(.005)
    else:raise RuntimeError('USB read removal did not complete cleanly')
    qmp.call('device_del',{'id':'usb-disk'})
    (directory/'usb-storage-removal.json').write_text(json.dumps({'verified':True,'pending_observed':True,'connected':connected,'disconnected':1})+'\n')


def reconnect_storage(qmp,progress,deadline,directory):
    import json
    # QOM unparenting also precedes backend destruction. Wait for the
    # authoritative deletion event; query-status pumps asynchronous QMP events.
    while time.monotonic()<deadline:
        qmp.call('query-status')
        if 'usb-disk' in qmp.deleted_devices:break
        time.sleep(.005)
    else:raise RuntimeError('QEMU did not finish deleting the old USB disk')
    retained={item['device'] for item in qmp.call('query-block')}
    drives=[]
    for lun in range(2):
        name=f'usb-lun{lun}'
        if name in retained:
            qmp.call('block_set_io_throttle',{'device':name,'bps':0,'bps_rd':0,'bps_wr':0,'iops':0,'iops_rd':0,'iops_wr':0})
        else:
            name=f'usb-replug{lun}'
            qmp.call('blockdev-add',{'driver':'raw','node-name':name,'file':{'driver':'file','filename':str(directory/f'usb-lun{lun}.raw')}})
        drives.append(name)
    before=len(progress())
    # Hot-added USB storage remains detached until its SCSI children exist.
    qmp.call('device_add',{'driver':storage_model(),'id':'usb-disk','bus':'usb.0','port':'3'})
    for lun,block in enumerate((512,4096)):
        qmp.call('device_add',{'driver':'scsi-hd','id':f'usb-disk-lun{lun}','drive':drives[lun],'bus':'usb-disk.0','scsi-id':0,'lun':lun,'logical_block_size':block,'physical_block_size':block})
    qmp.call('qom-set',{'path':'/machine/peripheral/usb-disk','property':'attached','value':True})
    while time.monotonic()<deadline:
        if f'USB topology connected={primary_inputs()+2+hub_depth()+int(network_enabled())+int(audio_enabled())} disconnected=1' in progress()[before:]:break
        time.sleep(.005)
    else:raise RuntimeError('USB disk did not re-enumerate')
    for down,keys in [(True,['ctrl','alt','f10']),(False,['f10','alt','ctrl'])]:
        for key in keys:
            qmp.call('input-send-event',{'events':[{'type':'key','data':{'down':down,'key':{'type':'qcode','data':key}}}]})
            time.sleep(.02)
    while time.monotonic()<deadline:
        text=progress()[before:]
        if 'USB storage reconnect rejected' in text or 'USB storage reconnect result=FAIL' in text or 'USB storage reconnect result=Err' in text:raise RuntimeError('USB reconnect guest verification failed')
        if 'USB storage reconnect started old-clients=retired' in text and 'USB storage reconnect result=Ok(2)' in text:break
        time.sleep(.005)
    else:raise RuntimeError('USB reconnect persisted-data verification timed out')
    (directory/'usb-storage-reconnect.json').write_text(json.dumps({'verified':True,'old_clients_retired':True,'luns':2,'full_disk_readback':True})+'\n')


def remove_storage_during_write(qmp,progress,deadline,directory):
    import json,re
    qmp.call('block_set_io_throttle',{'id':'usb-disk-lun0','bps':0,'bps_rd':0,'bps_wr':512,'iops':0,'iops_rd':0,'iops_wr':0})
    before=len(progress())
    for down,keys in [(True,['ctrl','alt','f11']),(False,['f11','alt','ctrl'])]:
        for key in keys:
            qmp.call('input-send-event',{'events':[{'type':'key','data':{'down':down,'key':{'type':'qcode','data':key}}}]})
            time.sleep(.02)
    while time.monotonic()<deadline:
        text=progress()[before:]
        if 'USB storage write-watch rejected' in text or 'USB storage write-watch ended' in text:raise RuntimeError('write-watch failed before unplug')
        if 'USB storage write-watch started' in text and re.search(r'USB bulk pending slot=\d+ endpoint='+('5 bytes=268' if storage_model()=='usb-uas' else '3 bytes=13'),text):break
        time.sleep(.005)
    else:raise RuntimeError('no pending native USB write status observed')
    # Disconnect the cable while I/O is live. Keep the QEMU SCSI children
    # alive until USB packets retire; destroying them first crashes QEMU UAS.
    qmp.call('qom-set',{'path':'/machine/peripheral/usb-disk','property':'attached','value':False})
    connected=primary_inputs()+2+hub_depth()+int(network_enabled())+int(audio_enabled())
    while time.monotonic()<deadline:
        text=progress()[before:]
        if 'USB storage write-watch ended result=Err(Device)' in text and f'USB topology connected={connected} disconnected=2' in text:break
        time.sleep(.005)
    else:raise RuntimeError('USB write removal did not complete cleanly')
    qmp.call('device_del',{'id':'usb-disk'})
    (directory/'usb-storage-write-removal.json').write_text(json.dumps({'verified':True,'pending_status_observed':True,'lun':0,'sector':32,'sectors':8,'connected':connected,'disconnected':2})+'\n')


def recover_storage_timeout(qmp,progress,deadline,directory):
    import json
    def throttle(rate):
        qmp.call('block_set_io_throttle',{'device':'usb-lun0','bps':0,'bps_rd':rate,'bps_wr':0,'iops':0,'iops_rd':0,'iops_wr':0})
    def trigger():
        for down,keys in [(True,['ctrl','alt','f12']),(False,['f12','alt','ctrl'])]:
            for key in keys:
                qmp.call('input-send-event',{'events':[{'type':'key','data':{'down':down,'key':{'type':'qcode','data':key}}}]})
                time.sleep(.02)
    # One 512-byte operation takes 1.6 s: exceeds the 1 s transfer bound,
    # but QEMU backend cancellation can finish within the separate 1 s fence.
    before=len(progress());throttle(320);trigger()
    while time.monotonic()<deadline:
        text=progress()[before:]
        if 'USB storage timeout-probe rejected' in text:raise RuntimeError('USB timeout probe rejected')
        if 'USB storage timeout-probe result=Err(Timeout)' in text:
            if not all(marker in text for marker in ('USB bulk pending','USB bulk recovery','dma=quiesced','USB '+storage_model().removeprefix('usb-').upper()+' recovery')):raise RuntimeError('USB timeout lacked endpoint/class recovery')
            break
        time.sleep(.005)
    else:raise RuntimeError('USB timeout recovery was not observed')
    throttle(0);before=len(progress());trigger()
    while time.monotonic()<deadline:
        text=progress()[before:]
        if 'USB storage timeout-probe rejected' in text or 'USB storage timeout-probe result=Err' in text:raise RuntimeError('USB I/O failed after recovery')
        if 'USB storage timeout-probe started verify=true' in text and 'USB storage timeout-probe result=Ok(2)' in text:break
        time.sleep(.005)
    else:raise RuntimeError('USB saved-data verification after recovery timed out')
    (directory/'usb-storage-recovery.json').write_text(json.dumps({'verified':True,'dma_quiesced':True,storage_model().removeprefix('usb-')+'_reset':True,'full_disk_readback':True})+'\n')


def verify_audio_samples(left,right,frames=24000):
    """Check the complete fixture sequence, allowing gain and quantization only.

    WAV contains samples, not host presentation timestamps. Even a perfect
    sequence cannot prove that the backend played without wall-clock gaps.
    """
    import math
    # LibMedia WSOLAAlgorithm uses a 20ms periodic Hann window and a
    # half-window overlap. Its initially zero history attenuates the first
    # 480 frames, even at playback rate 1. Model that transform explicitly.
    expected=[round(8192*math.sin(2*math.pi*440*i/48000)) *
              (.5*(1-math.cos(2*math.pi*i/960)) if i<480 else 1)
              for i in range(frames)]
    active=next((i for i,x in enumerate(left) if abs(x)>16),None)
    if active is None:raise ValueError('USB PCM sequence is empty')
    if len(left)!=len(right):raise ValueError('USB PCM sequence channel length mismatch')
    # Quantization makes the first few windowed frames zero. Search only the
    # short onset region; score every frame, without skipping the window.
    candidates=[]
    denominator=sum(x*x for x in expected[480:])
    for start in range(max(0,active-64),active+1):
        if len(left)<start+len(expected):continue
        observed=left[start:start+len(expected)]
        gain=sum(a*b for a,b in zip(observed[480:],expected[480:]))/denominator
        if not .12<=gain<=1.47:continue
        error=max(max(abs(a-gain*x),abs(b+gain*x)) for a,b,x in zip(observed,right[start:start+len(expected)],expected))
        candidates.append((error,start,gain))
    if not candidates:raise ValueError('USB PCM sequence has a missing start or tail')
    error,start,gain=min(candidates)
    if error>4:raise ValueError(f'USB PCM sequence differs from source: max error={error:.3f}')
    if any(abs(x)>4 for channel in (left,right) for x in channel[:start]) or any(abs(x)>4 for channel in (left,right) for x in channel[start+len(expected):]):
        raise ValueError('USB PCM sequence contains extra signal')
    return {'source_frames':len(expected),'leading_silence_frames':start,'trailing_silence_frames':len(left)-start-len(expected),'gain':gain,'max_sample_error':error,'sample_sequence_verified':True}


def verify_virtio_audio_cycles(serial, left, right, mixed=False):
    """The WAV backend concatenates submitted buffers, including any drain padding."""
    import re
    receipts = re.findall(r'AUDIO-CONSUMER end frames=(\d+) completed=(\d+) nonzero=(\d+)', serial)
    if len(receipts) != 3 or len(left) != len(right):
        raise ValueError('Expected three completed stereo playback cycles')
    cycles = []
    offset = 0
    for frames, completed, nonzero in receipts:
        frames = int(frames)
        end = offset + frames
        if frames != int(completed) or int(nonzero) == 0 or end > len(left):
            raise ValueError('Playback receipt disagrees with captured frame count')
        l, r = left[offset:end], right[offset:end]
        if mixed and cycles:
            # The browser source has opposite channel polarity. The independent
            # test worker has equal channels. Recover both at each sample time.
            browser = [(a - b) / 2 for a, b in zip(l, r)]
            report = verify_audio_samples(browser, [-v for v in browser])
            if abs(report['gain'] - cycles[0]['gain']) * 8192 > 4:
                raise ValueError('Changing test tone gain changed the browser channel')
            start = report['leading_silence_frames']
            stop = start + report['source_frames']
            tone = [(a + b) / 2 for a, b in zip(l[start:stop], r[start:stop])]
            amplitude = 4095 if len(cycles) == 1 else 2047
            if any(abs(abs(v) - amplitude) > 2 for v in tone):
                raise ValueError('Concurrent test tone missing or at incorrect mixer gain')
            edges = [i for i in range(1,len(tone)) if (tone[i] > 0) != (tone[i-1] > 0)]
            if not edges or edges[0] > 24 or len(tone)-edges[-1] > 24 or any(b-a != 24 for a,b in zip(edges,edges[1:])):
                raise ValueError('Concurrent 1 kHz PCM tone has a phase discontinuity')
            report['overlap_frames'] = len(tone)
            report['test_tone_gain_percent'] = 100 if len(cycles) == 1 else 50
        else:
            report = verify_audio_samples(l, r)
        cycles.append(report)
        offset = end
    if offset != len(left):
        raise ValueError('Playback capture contains frames outside the completed cycles')
    return cycles


def verify_audio(directory):
    """Real USB output smoke gate. Report gaps; do not claim continuity here."""
    if not audio_enabled():return None
    import wave,array,sys,json,re,statistics
    nonce=(directory/'https/https-nonce').read_text().strip()
    for cycle in range(1,4):
        result=json.loads((directory/f'https/usb-audio-result-{cycle}.json').read_text())
        if result!={'nonce':nonce,'cycle':cycle,'ended':True}:raise ValueError('USB media playback did not end successfully')
    text=(directory/'serial.log').read_text()
    receipts=re.findall(r'USB audio closed submitted=(\d+) completed=(\d+) nonzero=(\d+) result=0 clock=transfer',text)
    if len(receipts)!=3 or any(int(n)==0 or int(s)!=int(c) for s,c,n in receipts):raise ValueError('USB PCM worker did not complete three nonzero playback leases')
    timings=re.findall(r'USB audio timing periods=(\d+) first_submit_ns=(\d+) last_complete_ns=(\d+) max_idle_ns=(\d+) underruns=(\d+) restarts=(\d+) first_restart_packets=(\d+) clock=transfer',text)
    if len(timings)!=3:raise ValueError('USB PCM timing evidence missing')
    timing_summary=[]
    for receipt,timing in zip(receipts,timings):
        periods,first,last,idle,underruns,restarts,restart_packet=map(int,timing)
        if periods*480!=int(receipt[0]) or last<first or bool(restarts)!=bool(restart_packet) or restart_packet>periods*10:raise ValueError('USB PCM timing counters disagree with completed lease')
        timing_summary.append({'periods':periods,'observed_span_ns':last-first,'nominal_pcm_ns':periods*10_000_000,'max_idle_ns':idle,'ring_underruns':underruns,'ring_restarts':restarts,'first_restart_packets':restart_packet})
    with wave.open(str(directory/'usb-audio.wav')) as w:
        if (w.getnchannels(),w.getsampwidth(),w.getframerate())!=(2,2,48000):raise ValueError('USB capture format mismatch')
        frames=w.getnframes();samples=array.array('h',w.readframes(frames))
    if sys.byteorder!='little':samples.byteswap()
    left=samples[::2];right=samples[1::2];active=[i for i,x in enumerate(left) if abs(x)>16]
    if len(active)<16000:raise ValueError('USB capture lacks the half-second tone')
    peak=max(abs(x) for x in left)
    if not 1000<=peak<=12000:raise ValueError('USB tone amplitude mismatch')
    if sum(abs(a+b) for a,b in zip(left,right))>sum(abs(a) for a in left)*.01:raise ValueError('USB stereo polarity mismatch')
    crossings=[i for i in range(1,len(left)) if left[i-1]<=0<left[i]]
    periods=[b-a for a,b in zip(crossings,crossings[1:]) if 80<=b-a<=140]
    if len(periods)<100 or not 108<=statistics.median(periods)<=110:raise ValueError('USB tone frequency mismatch')
    gap=max((b-a-1 for a,b in zip(active,active[1:])),default=0)
    summary={'verified':True,'frames':frames,'active_frames':len(active),'peak':peak,'frequency_hz':48000/statistics.median(periods),'max_internal_silence_frames':gap,'continuity_verified':False,'scope':'USB PCM tone reached the QEMU WAV backend; continuity remains unqualified'}
    # The host admits a new lease only after the previous close. Each drain
    # leaves silence between complete clips; never join fragments into a pass.
    groups=[]
    for i in active:
        if not groups or i-groups[-1][-1]>=64:groups.append([])
        groups[-1].append(i)
    if len(groups)!=3:raise ValueError('USB PCM capture does not contain three separate playback cycles')
    cycles=[];clip_ranges=[]
    for group in groups:
        start=max(0,group[0]-64);end=group[-1]+1
        cycle=verify_audio_samples(left[start:end],right[start:end]);cycles.append(cycle)
        clip_ranges.append((start+cycle['leading_silence_frames'],cycle['source_frames']))
    summary.update({'cycles':cycles,'sample_sequence_verified':True,'source_frames':72000,'leases_verified':3,'owner_timing':timing_summary,'transport_starvation_free':all(t['ring_restarts']==0 for t in timing_summary)})
    import audio_capture_timing
    summary['backend_writes']=audio_capture_timing.verify(directory,frames,clip_ranges)
    (directory/'usb-audio-output.json').write_text(json.dumps(summary,indent=2)+'\n');return summary


def exercise_audio(progress,directory,deadline,composite=False):
    if not audio_enabled() and not composite:return
    import json
    import re
    nonce=(directory/'https/https-nonce').read_text().strip()
    for cycle in range(1,4):
        result=directory/f'https/usb-audio-result-{cycle}.json';stage=min(deadline,time.monotonic()+10)
        while time.monotonic()<stage:
            text=progress() or ''
            if result.exists():
                if json.loads(result.read_text())!={'nonce':nonce,'cycle':cycle,'ended':True}:raise ValueError('USB media fixture failed')
                receipts=re.findall(r'USB audio closed submitted=(\d+) completed=(\d+) nonzero=(\d+) result=0 clock=transfer',text)
                if len(receipts)>(3 if composite else cycle):raise ValueError('USB media has unexpected playback leases')
                if len(receipts)>=cycle:
                    if any(int(s)!=int(c) or int(n)==0 for s,c,n in receipts):raise ValueError('USB media lease did not drain')
                    if cycle<3 and len(receipts)==cycle:
                        path=directory/'https/usb-audio-next.json';temporary=path.with_suffix('.tmp')
                        temporary.write_text(json.dumps({'nonce':nonce,'cycle':cycle+1}));temporary.replace(path)
                    break
            time.sleep(.01)
        else:raise TimeoutError(f'USB media cycle {cycle} did not finish before navigation')


def composite_enabled():
    value = os.environ.get('ALUMINOS_USB_COMPOSITE', '0')
    if value not in ('0', '1', 'hid-storage', 'audio-storage', 'audio-storage-pair'):
        raise ValueError('ALUMINOS_USB_COMPOSITE must be 0, 1, hid-storage, audio-storage or audio-storage-pair')
    if value != '0' and not enabled():
        raise ValueError('Composite HID requires USB input')
    if value in ('hid-storage','audio-storage','audio-storage-pair') and storage_enabled():
        raise ValueError('Mixed composite storage uses its own disposable disk workload')
    if value in ('audio-storage','audio-storage-pair') and audio_enabled():
        raise ValueError('Composite audio must be the only USB audio device')
    return value != '0'


def composite_worker_command(mode,uid,backing):
    from pathlib import Path
    native=mode in ('audio-storage','audio-storage-pair')
    script='usbip_worker.py' if native else 'usb_gadget.py'
    extra=['--two-disks'] if mode=='audio-storage-pair' else ([str(backing)] if mode=='hid-storage' else [])
    return ['sudo','-n','python3','-B',str(Path(__file__).with_name(script)),'--serve',str(uid),*extra]


def composite_session_uid():
    # VFIO orchestration needs root, but PipeWire belongs to its invoking user.
    return int(os.environ.get('SUDO_UID',0)) if os.getuid()==0 else os.getuid()


def exercise_composite(qmp, progress, deadline, directory):
    if not composite_enabled():
        return None
    import json
    import select
    import subprocess
    from pathlib import Path
    native = os.environ.get('ALUMINOS_USB_COMPOSITE') in ('audio-storage','audio-storage-pair')
    mixed = os.environ.get('ALUMINOS_USB_COMPOSITE') in ('hid-storage','audio-storage','audio-storage-pair')
    disks=2 if os.environ.get('ALUMINOS_USB_COMPOSITE')=='audio-storage-pair' else 1
    interfaces = (3,) if native else (0,1)
    backing = directory/'usb-composite-disk.raw'
    if mixed and not native:
        if backing.exists(): raise RuntimeError('Retain previous composite disk evidence')
        backing.write_bytes(storage_fixture())
    if native:
        from usb_audio_sink import build_probe
        build_probe()
    worker = subprocess.Popen(composite_worker_command(os.environ['ALUMINOS_USB_COMPOSITE'],composite_session_uid(),backing),
        stdin=subprocess.PIPE, stdout=subprocess.PIPE,
        stderr=(directory/'usb-composite-worker.log').open('w'), text=True, bufsize=1)
    attached = False
    audio_cycle=0
    raw_progress=progress
    def progress():
        nonlocal audio_cycle
        text=raw_progress()
        if native and audio_cycle in (1,2):
            import re
            receipt=directory/f'https/usb-audio-result-{audio_cycle}.json'
            nonce=(directory/'https/https-nonce').read_text().strip()
            closed=re.findall(r'USB audio closed submitted=(\d+) completed=(\d+) nonzero=(\d+) result=0 clock=transfer',text)
            if receipt.exists() and json.loads(receipt.read_text())=={'nonce':nonce,'cycle':audio_cycle,'ended':True} and len(closed)==audio_cycle:
                if any(s!=c or int(n)==0 for s,c,n in closed):raise ValueError('Composite audio did not drain')
                audio_cycle+=1
                gate=directory/'https/usb-audio-next.json';temporary=gate.with_suffix('.tmp')
                temporary.write_text(json.dumps({'nonce':nonce,'cycle':audio_cycle}));temporary.replace(gate)
        return text
    def receive():
        limit = min(deadline, time.monotonic()+12)
        while time.monotonic() < limit:
            progress()
            if select.select([worker.stdout], [], [], .01)[0]:
                line = worker.stdout.readline()
                if not line:
                    raise RuntimeError('Composite fixture worker exited; inspect usb-composite-worker.log')
                return json.loads(line)
        raise TimeoutError('Composite fixture worker timed out')
    def request(command, **arguments):
        worker.stdin.write(json.dumps(dict(command=command, **arguments))+'\n')
        worker.stdin.flush()
        result = receive()
        with (directory/'usb-composite-transcript.jsonl').open('a') as log:
            log.write(json.dumps(dict(command=command, arguments=arguments, result=result))+'\n')
        return result
    def key(interface, usage, modifier=0):
        request('write', interface=interface, report=[modifier,0,usage,0,0,0,0,0])
        request('write', interface=interface, report=[0]*8)
    try:
        identity = receive()
        before = len(progress())
        qmp.call('device_add', {'driver':'usb-host', 'id':'usb-composite', 'bus':'usb.0', 'port':'6',
                               'hostbus':identity['bus'], 'hostaddr':identity['address']})
        attached = True
        limit = min(deadline,time.monotonic()+10)
        while time.monotonic() < limit:
            if 'USB topology connected=' in progress()[before:]:
                break
            time.sleep(.01)
        else:
            raise TimeoutError('Guest did not enumerate composite HID')
        storage_start = len(progress())
        if native:
            limit=min(deadline,time.monotonic()+8)
            while time.monotonic()<limit:
                if 'USB audio client published' in progress()[before:]:break
                time.sleep(.01)
            else:raise TimeoutError('Composite audio client was not published')
            nonce=(directory/'https/https-nonce').read_text().strip()
            gate=directory/'https/usb-audio-next.json';temporary=gate.with_suffix('.tmp')
            temporary.write_text(json.dumps({'nonce':nonce,'cycle':1}));temporary.replace(gate)
            audio_cycle=1
            limit=min(deadline,time.monotonic()+5)
            while time.monotonic()<limit:
                if request('state')['audio_bytes']>0:break
                time.sleep(.005)
            else:raise TimeoutError('Composite audio did not begin before storage/HID exercise')
        if mixed:
            limit = min(deadline,time.monotonic()+8)
            while time.monotonic() < limit:
                if progress()[before:].count('USB storage client published')>=disks: break
                time.sleep(.01)
            else: raise TimeoutError('Mixed composite storage was not published')
            for down,keys in [(True,['ctrl','alt','f8']),(False,['f8','alt','ctrl'])]:
                for name in keys:
                    qmp.call('input-send-event',{'events':[{'type':'key','data':{'down':down,'key':{'type':'qcode','data':name}}}]})
                    time.sleep(.012)
        if not native:request('leds')
        transitions = []
        for interface in interfaces:
            for state in (2,0):
                key(interface, 0x39)  # CapsLock, sent only through this interface.
                seen = [[] for _ in interfaces]
                limit = min(deadline,time.monotonic()+5)
                while time.monotonic() < limit:
                    reports = [[f"{request('state')['leds']:02x}"]] if native else request('leds')
                    for index in range(len(interfaces)): seen[index].extend(reports[index])
                    if all(f'{state:02x}' in values for values in seen): break
                    time.sleep(.01)
                else: raise TimeoutError('Composite LED fanout did not reach both interfaces: '+repr(seen))
                transitions.append(dict(interface=interface, state=state, reports=seen))
        # The ordinary typing check has already focused the real document editor.
        # Replace its value through the fixture HID interface(s), with no QMP keys.
        key(interfaces[0],4,1)  # Ctrl+A
        key(interfaces[0],4)
        key(interfaces[-1],5)
        nonce = (directory/'https/https-nonce').read_text().strip()
        receipt = directory/'https/system-runner-text.json'
        limit = min(deadline,time.monotonic()+5)
        while time.monotonic() < limit:
            progress()
            if receipt.exists() and json.loads(receipt.read_text()) == {'nonce':nonce,'value':'ab'}:
                break
            time.sleep(.01)
        else: raise TimeoutError('Composite interfaces did not type ab in the document editor')
        if mixed:
            limit = min(deadline,time.monotonic()+10)
            while time.monotonic() < limit:
                text = progress()[storage_start:]
                if 'USB storage diagnostic result=FAIL' in text or 'USB storage consumer result=FAIL' in text:
                    raise RuntimeError('Mixed composite disk diagnostic failed')
                if f'USB storage diagnostic result=PASS luns={disks} cycles=8' in text and f'joined=1 luns={disks} cancelled=false' in text: break
                time.sleep(.01)
            else: raise TimeoutError('Mixed composite disk did not complete read/write/flush')
            expected = storage_fixture()
            expected[7*512:15*512] = bytes((7*17+i*7)%251 for i in range(4096))
            if native:
                import hashlib
                state=request('state');expected_hash=hashlib.sha256(expected).hexdigest()
                if state['media_sha256'] != expected_hash or disks==2 and state['secondary_sha256']!=expected_hash:
                    raise RuntimeError('Mixed composite disk full-image mismatch')
            elif backing.read_bytes() != expected: raise RuntimeError('Mixed composite disk full-image mismatch')
        audio_result=None
        if native:
            exercise_audio(progress,directory,deadline,composite=True)
            capture=request('capture')
            audio_result=verify_composite_pcm(Path(capture['path']).read_bytes())
            (directory/'usb-composite-clock.json').write_text(json.dumps(capture['clock'])+'\n')
            audio_result['host_clock_artifact']=str(directory/'usb-composite-clock.json')
            from usb_audio_sink import verify as verify_clock
            if len(capture['clock'])!=3:raise ValueError('Expected three live host audio leases')
            audio_result['host_clock_summary']=[verify_clock(r,expected=r['source_bytes']) for r in capture['clock']]
            if sum(r['source_bytes'] for r in capture['clock'])!=capture['bytes']:
                raise ValueError('Host audio did not receive all USB PCM')
            audio_result['continuity_verified']=True
            audio_result['scope']='Live USB PCM consumed by private PipeWire clocked sink; physical output not measured'
            audio_result['interleaving']=verify_composite_interleaving(json.loads(Path(capture['trace']).read_text()),second=disks==2)
            (directory/'usb-composite-audio.json').write_text(json.dumps(audio_result,indent=2)+'\n')
        before = len(progress())
        if native:request('write', interface=3, report=[34,0,0,0,0,0,0,0])
        else:
            request('write', interface=0, report=[2,0,0,0,0,0,0,0])
            request('write', interface=1, report=[32,0,0,0,0,0,0,0])
        limit = min(deadline,time.monotonic()+5)
        while time.monotonic() < limit:
            text = progress()[before:]
            if all(f'key: {name}, state: Pressed' in text for name in ('LeftShift','RightShift')): break
            time.sleep(.01)
        else: raise TimeoutError('Both composite interfaces did not retain held modifiers')
        before = len(progress())
        qmp.call('device_del', {'id':'usb-composite'})
        attached = False
        limit = min(deadline,time.monotonic()+5)
        while time.monotonic() < limit:
            text = progress()[before:]
            if 'USB topology connected=' in text and all(f'key: {name}, state: Released' in text for name in ('LeftShift','RightShift')): break
            time.sleep(.01)
        else: raise TimeoutError('Guest did not retire composite HID and release both modifiers')
        result = dict(verified=True, identity=identity, leds=transitions, text='ab', removed=True, held_modifiers_released=True, storage_verified=mixed, audio=audio_result)
        (directory/'usb-composite.json').write_text(json.dumps(result,indent=2)+'\n')
        return result
    finally:
        if attached:
            try:
                qmp.call('device_del', {'id':'usb-composite'})
            except (OSError, RuntimeError):
                pass  # Preserve the original VM failure and still release the gadget.
        worker.stdin.close()
        try:
            worker.wait(timeout=12)
        except subprocess.TimeoutExpired:
            worker.terminate()
            raise RuntimeError('Composite fixture worker did not clean up')
        if worker.returncode:
            raise RuntimeError('Composite fixture cleanup failed')


def verify_composite_pcm(pcm):
    import array,sys
    if len(pcm)%4:raise ValueError('Composite PCM is not complete stereo frames')
    samples=array.array('h',pcm)
    if sys.byteorder!='little':samples.byteswap()
    left=samples[::2];right=samples[1::2]
    groups=[]
    for i,value in enumerate(left):
        if abs(value)<=16:continue
        if not groups or i-groups[-1][-1]>=64:groups.append([])
        groups[-1].append(i)
    if len(groups)!=3:raise ValueError(f'Composite audio has {len(groups)} clips, expected three')
    cycles=[]
    covered=0
    for group in groups:
        start=max(0,group[0]-64);end=min(len(left),group[-1]+65)
        if any(abs(x)>4 for channel in (left,right) for x in channel[covered:start]):
            raise ValueError('Composite audio has signal outside complete clips')
        cycles.append(verify_audio_samples(left[start:end],right[start:end],frames=96000))
        covered=end
    if any(abs(x)>4 for channel in (left,right) for x in channel[covered:]):
        raise ValueError('Composite audio has an unexpected tail')
    return dict(sample_sequence_verified=True,source_frames=288000,cycles=cycles,
                continuity_verified=False,scope='PCM received by USB/IP peripheral; physical presentation not measured')


def verify_composite_interleaving(trace,second=False):
    if trace.get('overflow'):raise ValueError('Composite transfer trace overflowed')
    events=trace['events']
    if any(e['order']!=i for i,e in enumerate(events)):
        raise ValueError('Composite transfer order is incomplete')
    if any(b['time_ns']<a['time_ns'] for a,b in zip(events,events[1:])):
        raise ValueError('Composite transfer clock went backwards')
    audio=[e for e in events if e['endpoint']==1 and not e['direction'] and e['nonzero']]
    result={}
    functions=[('storage_out',2,0),('storage_in',2,1),('hid_in',3,1)]
    if second:functions.extend([('storage2_out',4,0),('storage2_in',4,1)])
    for name,endpoint,direction in functions:
        witness=None
        for event in events:
            if (event['endpoint'],event['direction'])!=(endpoint,direction) or event['bytes']<(8 if endpoint==3 else 512) or not event['nonzero']:continue
            before=next((a for a in reversed(audio) if a['order']<event['order']),None)
            after=next((a for a in audio if a['order']>event['order']),None)
            if before is None or after is None:continue
            # Witness actual interleaving within a short PCM interval, rather
            # than a request merely falling between unrelated playback leases.
            if after['time_ns']-before['time_ns']>100_000_000:continue
            witness=dict(before=before['order'],transfer=event['order'],after=after['order'],
                         span_ns=after['time_ns']-before['time_ns']);break
        if witness is None:raise ValueError('No audio-bracketed '+name+' transfer')
        result[name]=witness
    return dict(verified=True,witnesses=result,scope='Completed transfers interleaved with nonzero audio; not physical presentation timing')
