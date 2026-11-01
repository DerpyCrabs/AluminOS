import unittest
import json
from pathlib import Path
import tempfile
from window_progress import assess, PULSE_TAG, WORK_TAG


def event(n, ns, view, phase='animation-pulse', op=1, tag=PULSE_TAG):
    return dict(sequence=n, guest_ns=ns, view=view, kind=phase,
                operation=op, detail=(1 << 32) | tag)


class WindowProgress(unittest.TestCase):
    def workload(self, pulses):
        rows = [event(1, 1, 2),
                event(2, 10_000_000, 1, 'work-start', 7, WORK_TAG)]
        rows += [event(3+i, t, 2) for i,t in enumerate(pulses)]
        rows += [event(len(rows)+1, 610_000_000, 1, 'work-end', op=7, tag=WORK_TAG),
                 event(len(rows)+2, 620_000_000, 2)]
        return rows

    def test_shared_event_loop_fails_even_when_both_windows_eventually_finish(self):
        result=assess(self.workload([]),1,2,7)
        self.assertFalse(result['passed'])
        self.assertEqual(result['max_peer_gap_ms'],600)

    def test_independent_progress_passes(self):
        self.assertTrue(assess(self.workload(range(20_000_000,610_000_000,16_000_000)),1,2,7)['passed'])

    def test_one_callback_cannot_hide_long_boundary_gap(self):
        self.assertFalse(assess(self.workload([300_000_000]),1,2,7)['passed'])

    def test_missing_work_or_inactive_peer_is_not_a_pass(self):
        rows=self.workload([])
        for subset in (rows[1:], rows[:-1], rows[:2]):
            with self.assertRaises(ValueError):assess(subset,1,2,7)

    def test_another_view_cannot_satisfy_peer_progress(self):
        rows=self.workload(range(20_000_000,610_000_000,16_000_000))
        for row in rows[2:-2]:row['view']=3
        self.assertFalse(assess(rows,1,2,7)['passed'])

    def test_lost_or_duplicated_trace_cannot_pass(self):
        rows=self.workload(range(20_000_000,610_000_000,16_000_000))
        with self.assertRaisesRegex(ValueError,'incomplete trace'):
            assess(rows,1,2,7,dropped=1)
        for incomplete in (rows[:3]+rows[4:], rows+[rows[-1]]):
            with self.assertRaisesRegex(ValueError,'incomplete trace'):
                assess(incomplete,1,2,7)

    def test_worker_cannot_be_its_own_peer(self):
        with self.assertRaisesRegex(ValueError,'distinct windows'):
            assess(self.workload([]),1,1,7)

    def test_execution_markers_do_not_acknowledge_application_content(self):
        import guest_timing
        rows=self.workload(range(20_000_000,610_000_000,16_000_000))
        rows[0]=event(1,1,2,'input')
        self.assertIsNone(guest_timing.presented_after(rows,0,2,1))

    def test_fixture_clones_normal_assets_without_mutating_source(self):
        import flow
        from window_progress import prepare
        with tempfile.TemporaryDirectory(dir=flow.ROOT/'target') as directory:
            root=Path(directory)
            binary=root/'backend';binary.write_bytes(b'fixture binary, never executed')
            frontend=root/'frontend';frontend.mkdir()
            (frontend/'index.html').write_text('<html><body>normal client</body></html>')
            normal=root/'normal'
            flow.prepare_backend(binary,frontend,normal,32500)
            before=(normal/'dist/client/index.html').read_bytes()
            probe=root/'probe';record=prepare(normal,probe)
            self.assertEqual((normal/'dist/client/index.html').read_bytes(),before)
            self.assertIn('600', (probe/'dist/client/assets/browser-progress.html').read_text())
            for name,digest in record['frontend'].items():
                self.assertEqual(flow.oracle.file_digest(probe/'dist/client'/name),digest)
            self.assertEqual(json.loads((probe/'config.json').read_text())['mediaDirs'][0]['path'],str(probe/'library'))
            with self.assertRaises(FileExistsError):prepare(normal,probe)

    def test_existing_foreign_standalone_document_is_rejected(self):
        import flow
        with tempfile.TemporaryDirectory(dir=flow.ROOT/'target') as directory:
            root=Path(directory);binary=root/'backend';binary.write_bytes(b'never executed')
            frontend=root/'frontend';(frontend/'assets').mkdir(parents=True)
            (frontend/'assets/desktop-ux.html').write_text('foreign document')
            with self.assertRaisesRegex(ValueError,'standalone document collision'):
                flow.prepare_backend(binary,frontend,root/'output',32500)

class BrowserProgress(unittest.TestCase):
    def events(self,frames=True,inside=True):
        from window_progress import name_hash
        rows=[]
        def mark(ns,view,name):
            row=dict(guest_ns=ns*1000000,view=view,kind='user-mark',operation=name_hash(name),detail=0)
            rows.append(row);return row
        mark(100,7,'aluminos.work.js.start');mark(700,7,'aluminos.work.js.end')
        for ns in [50,*range(120,700,40),750] if inside else [50,750]:
            pulse=mark(ns,8,'aluminos.peer.pulse')
            if frames:rows.append(dict(guest_ns=(ns+10)*1000000,view=8,kind='content-presented',operation=pulse,detail=0))
        rows.sort(key=lambda r:r['guest_ns'])
        for sequence,row in enumerate(rows,1):row['sequence']=sequence
        for row in rows:
            if isinstance(row['operation'],dict):row['operation']=row['operation']['sequence']
        return rows
    def test_javascript_progress_without_published_frames_is_not_success(self):
        from window_progress import assess_browser
        self.assertTrue(assess_browser(self.events(),7,8,'js')['passed'])
        self.assertFalse(assess_browser(self.events(frames=False),7,8,'js')['passed'])
        self.assertFalse(assess_browser(self.events(inside=False),7,8,'js')['passed'])
        rows=self.events()
        for row in rows:
            if row['kind']=='content-presented':row['operation']=0
        self.assertFalse(assess_browser(rows,7,8,'js')['passed'])

if __name__=='__main__':unittest.main()
