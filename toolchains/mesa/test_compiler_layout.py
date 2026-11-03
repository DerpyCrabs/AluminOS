import unittest
from compiler_layout import section


class CompilerLayout(unittest.TestCase):
    def test_layout_extraction_requires_unique_pinned_boundaries(self):
        self.assertEqual(section('start fields end', 'start', 'end'), ' fields ')
        for text in ['fields end', 'start fields', 'start start fields end', 'start fields end end', 'end fields start']:
            with self.assertRaises(ValueError):
                section(text, 'start', 'end')


if __name__ == '__main__':
    unittest.main()
