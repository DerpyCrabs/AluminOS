"""Read-only bounded saved-stack evidence for an x86 workspace timeout."""
import re

def complete_read(raw,address):
    rows=re.findall(r'^([0-9a-fA-F]{16}): (0x[0-9a-fA-F]{16}) (0x[0-9a-fA-F]{16})\r?$',raw,re.M)
    return len(rows)==16 and all(int(row[0],16)==address+index*16 for index,row in enumerate(rows))


def capture(call,registers):
    result={}
    # The launcher admits one CPU. Preserve raw memory without guessing an
    # exception vector/error-code layout or treating CR2 as necessarily current.
    raw=registers.get('0','')
    for name in ('RSP','RBP'):
        values=re.findall(r'\b'+name+r'=([0-9a-fA-F]{16})\b',raw)
        if len(values)!=1:
            result[name]={'error':'one complete register required'};continue
        address=int(values[0],16)
        if address==0 or address>>47 not in (0,131071) or address%8:
            result[name]={'error':'aligned canonical nonzero address required'};continue
        try:
            memory=call('human-monitor-command',{'command-line':f'x /32gx 0x{address:016x}','cpu-index':0})
            result[name]={'address':f'{address:016x}','words':32,'raw':memory,'complete':complete_read(memory,address)}
        except Exception as error:result[name]={'address':f'{address:016x}','error':repr(error)}
    return result


def preflight(call):
    """Explicit opt-in pause/read/resume; caller must prove physical input after it."""
    call('stop')
    try:
        status=call('query-status')
        if status.get('running') is not False:raise ValueError('stopped vCPU required')
        registers={'0':call('human-monitor-command',{'command-line':'info registers','cpu-index':0})}
        stacks=capture(call,registers)
        # Optimized native code may use RBP as an ordinary register. Preserve
        # its read/error, while requiring the actual stack pointer's full read.
        if not stacks['RSP'].get('complete'):
            raise ValueError('complete bounded RSP stack read required')
        return {'status':status,'registers':registers,'stacks':stacks}
    finally:call('cont')
