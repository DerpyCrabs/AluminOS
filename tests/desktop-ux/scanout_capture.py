"""Pause only at an attested completed source; retain every failed observation."""
import time
from scanout_samples import SourceInFlight, source_descriptor


def completed_source(qmp,collect,record,timeout=5,attempts=32):
    deadline=time.monotonic()+timeout
    for attempt in range(attempts):
        qmp.call('stop')
        events=collect()
        try:
            descriptor=source_descriptor(events)
        except SourceInFlight as error:
            record(dict(attempt=attempt,ready=False,last_sequence=events[-1]['sequence'],reason=str(error)))
            if time.monotonic()>=deadline or attempt+1==attempts:
                raise TimeoutError('no completed scanout source within capture bound') from error
            qmp.call('cont')
            time.sleep(.005)
        else:
            record(dict(attempt=attempt,ready=True,last_sequence=events[-1]['sequence'],frame=descriptor['frame']))
            return events,descriptor
    raise ValueError('positive capture attempt bound required')
