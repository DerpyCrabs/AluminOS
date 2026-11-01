"""Execute the exact copied-frontend paste upgrade guard; never build assets."""
import hashlib,os,shutil,tempfile,unittest
from pathlib import Path
ROOT=Path(__file__).resolve().parents[3]
class Upgrade(unittest.TestCase):
    def test_exact_previous_helper_upgrades_and_unknown_bytes_are_preserved(self):
        path=os.environ.get('DERP_TEST_PASTE_PREIMAGE')
        if path is None:self.skipTest('authenticated prior copied helper required')
        previous=Path(path).read_bytes();self.assertEqual(hashlib.sha256(previous).hexdigest(),'7e63e67c7489d0df2053fb60d039f329c151cdceb86b2c6895179ff830624498')
        source=(ROOT/'apps/derp/build.py').read_text();start=source.index("paste=reference/'src/desktop/aluminos-native-paste.ts'");end=source.index('if stage < 3:',start);guard=compile(source[start:end],str(ROOT/'apps/derp/build.py'),'exec')
        (ROOT/'target').mkdir(exist_ok=True)
        for content in [previous,b'unknown helper', (ROOT/'apps/derp/frontend/native-paste.ts').read_bytes()]:
            with tempfile.TemporaryDirectory(dir=ROOT/'target',prefix='paste-upgrade-')as temporary:
                reference=Path(temporary)/'source';target=reference/'src/desktop/aluminos-native-paste.ts';target.parent.mkdir(parents=True);target.write_bytes(content);env={'reference':reference,'here':ROOT/'apps/derp','hashlib':hashlib,'shutil':shutil}
                if content==b'unknown helper':
                    with self.assertRaisesRegex(SystemExit,'unexpected'):exec(guard,env)
                    self.assertEqual(target.read_bytes(),content);self.assertFalse((reference.parent/'native-paste-before-readonly.ts').exists())
                else:
                    exec(guard,env);self.assertEqual(target.read_bytes(),(ROOT/'apps/derp/frontend/native-paste.ts').read_bytes())
                    if content==previous:self.assertEqual((reference.parent/'native-paste-before-readonly.ts').read_bytes(),previous)
if __name__=='__main__':unittest.main()
