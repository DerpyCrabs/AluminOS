import unittest
from frame_layout import Layouts
import oracle

class LayoutTests(unittest.TestCase):
    def events(self,identity=7):
        return [dict(sequence=n,guest_ns=n,kind=kind,view=view,operation=operation,detail=detail)
                for n,kind,view,operation,detail in [
                    (1,'layout-begin',2,identity,(1<<32)|1),
                    (2,'layout-window',3,(10<<32)|20,(300<<32)|200),
                    (3,'layout-control',1,(30<<32)|40,(100<<32)|30),
                    (4,'layout-end',2,identity,3)]]
    def test_only_complete_scanout_replaces_geometry(self):
        state=Layouts();events=self.events()
        for row in events[:-1]:state.observe(row)
        self.assertIsNone(state.current)
        state.observe(events[-1]);self.assertEqual(state.focused_bounds(),(10,20,300,200))
        frame=oracle.ObservedFrame((400,300,bytes(400*300*3)),state.current)
        self.assertEqual(oracle.focused_bounds(frame),(10,20,300,200))
        self.assertEqual(oracle.launcher_address(frame),(30,40,100,30))
        self.assertTrue(oracle.launcher_open(frame))
    def test_missing_duplicate_mismatched_and_unknown_focus_rejected(self):
        for change in ('missing','duplicate','identity','focus','controls'):
            with self.subTest(change=change):
                state=Layouts();events=self.events()
                if change=='missing':events.pop(1)
                if change=='duplicate':events[2].update(kind='layout-window',view=3)
                if change=='identity':events[-1]['operation']=8
                if change=='focus':events[-1]['detail']=99
                if change=='controls':events[0]['detail']=1
                for row in events:state.observe(row)
                self.assertIsNone(state.current)
    def test_layout_change_during_capture_never_falls_back_to_color_guess(self):
        frame=oracle.ObservedFrame((400,300,bytes(400*300*3)),None)
        with self.assertRaisesRegex(ValueError,'stable scanout'):oracle.focused_bounds(frame)
        with self.assertRaisesRegex(ValueError,'stable scanout'):oracle.launcher_address(frame)


class PopupLayoutTests(unittest.TestCase):
    def test_output_extent_belongs_to_the_complete_scanout_transaction(self):
        rows=LayoutTests().events()
        output=dict(sequence=0,guest_ns=2,kind='layout-output',view=2,operation=(800<<32)|600,detail=7)
        for wrong in (False,True):
            events=[dict(e) for e in rows];events.insert(1,{**output,'detail':8 if wrong else 7})
            state=Layouts()
            for index,event in enumerate(events,1):event['sequence']=index;state.observe(event)
            if wrong:self.assertIsNone(state.current)
            else:self.assertEqual(state.current['output'],(800,600))
    def test_popup_count_and_complete_transaction_required(self):
        events=LayoutTests().events()
        events[0]['detail']|=1<<48
        events.insert(-1,dict(sequence=4,guest_ns=4,kind='layout-popup',view=40,operation=(310<<32)|20,detail=(200<<32)|100))
        events[-1]['sequence']=5
        state=Layouts()
        for event in events:state.observe(event)
        self.assertEqual(state.current['popups'],{40:(310,20,200,100)})
        for mutation in ('missing','wrong-count','duplicate'):
            changed=[dict(e) for e in events]
            if mutation=='missing':changed.pop(-2)
            if mutation=='wrong-count':changed[0]['detail']+=1<<48
            if mutation=='duplicate':changed.insert(-1,dict(changed[-2]))
            for index,event in enumerate(changed,1):event['sequence']=index
            state=Layouts()
            for event in changed:state.observe(event)
            self.assertIsNone(state.current,mutation)

if __name__=='__main__':unittest.main()
