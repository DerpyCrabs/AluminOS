import unittest
from oracle import current, marker, ready, retired

URL='https://aluminos.test/shell-navigation/a'
NONCE='a'*32

def document(identity, complete=True, url=URL, view=1):
    return f'Shell browser document view={view} id=1:{identity} complete={str(complete).lower()} url={url}\n'

def response(visit, color, page='a', nonce=NONCE):
    return f'NAVIGATION RESPONSE page={page} visit={visit} color={color[0]},{color[1]},{color[2]} nonce={nonce}\n'

class Navigation(unittest.TestCase):
    def test_latest_current_document_cannot_fall_back_to_old_complete(self):
        serial=document(10)+document(11,False)
        self.assertEqual(current(serial,1),((1,11),False,URL));self.assertIsNone(ready(serial,1,URL))
        self.assertIsNone(current(serial,3))

    def test_reload_requires_replacement_complete_current_document(self):
        for value in (document(10),document(11,False),document(11,url=URL+'/wrong'),document(0)):
            with self.subTest(value=value):self.assertIsNone(ready(value,1,URL,departed=(1,10)))
        self.assertEqual(ready(document(11),1,URL,departed=(1,10)),(1,11))

    def test_history_accepts_saved_identity_and_marker_without_http(self):
        saved={(1,10):(URL,(33,117,149))}
        self.assertEqual(ready(document(10),1,URL,departed=(1,11)),(1,10))
        self.assertEqual(marker('',NONCE,saved,1,10,URL),(33,117,149))
        self.assertIsNone(marker('',NONCE,saved,1,10,URL+'/wrong'))
        # The restored document keeps its own payload, not a later response.
        self.assertEqual(marker(response(3,(35,191,127)),NONCE,saved,1,10,URL),(33,117,149))

    def test_document_namespace_is_part_of_identity(self):
        serial=document(10).replace('id=1:', 'id=2:')
        self.assertEqual(ready(serial,1,URL,departed=(1,10)),(2,10))
        self.assertIsNone(current(document(10).replace('id=1:10','id=10'),1))

    def test_fresh_response_marker_is_bound_to_page_nonce_and_view(self):
        log=response(1,(33,117,149))+response(2,(34,154,202))+response(3,(35,191,127),page='b')
        self.assertEqual(marker(log,NONCE,{},1,20,URL),(34,154,202))
        self.assertIsNone(marker(log,'b'*32,{},1,20,URL))
        self.assertIsNone(marker('',NONCE,{(3,20):(URL,(1,2,3))},1,20,URL))

    def test_retirement_requires_collection_fifo_then_exact_native_identity(self):
        lines=['Shell retirement collected view=3','Shell retirement barrier view=3','shell-closed view=3 proof=1']
        self.assertTrue(retired('\n'.join(lines),3))
        for value in ('\n'.join(reversed(lines)),'\n'.join(lines).replace('view=3','view=30'),'\n'.join(lines[1:])):
            with self.subTest(value=value):self.assertFalse(retired(value,3))

if __name__=='__main__':unittest.main()
