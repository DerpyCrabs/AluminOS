import unittest
from suspension_oracle import check


def proof():
    return '\n'.join([
        'output-suspended physical=1024x64 logical=1024x768',
        'input-dispatch command=ViewPointer { kind: 1, buttons: 0 } result=Ok(Completed)',
        'input-dispatch command=ViewKey { key: LeftControl, state: Released, modifiers: 0 } result=Ok(Completed)',
        'output-suspended-drain reports=12',
    ])


class Suspension(unittest.TestCase):
    def test_accepts_retained_logical_output_and_completed_releases(self):
        self.assertEqual(check(proof())['reports'], 12)
        # An unchanged logical shell viewport remains compatible.
        self.assertEqual(check(proof()+'\nShell viewport view=2 width=1024 height=768')['logical'], [1024, 768])

    def test_rejects_changed_logical_output(self):
        with self.assertRaises(ValueError): check(proof().replace('logical=1024x768', 'logical=1024x64'))

    def test_requires_reports_inside_the_suspended_phase(self):
        value = 'output-suspended-drain reports=12\n'+proof().replace('output-suspended-drain reports=12', '')
        with self.assertRaises(ValueError): check(value)

    def test_requires_completed_not_busy_releases(self):
        for marker in ('ViewPointer', 'ViewKey'):
            with self.subTest(marker=marker), self.assertRaises(ValueError):
                check('\n'.join(line.replace('Completed', 'Busy') if marker in line else line for line in proof().splitlines()))

    def test_rejects_incompatible_presentation_and_failed_recovery(self):
        for marker in ('surface-composition damage-rectangles=1', 'Shell viewport view=2 width=1024 height=64',
                       'TEST FAIL', 'output-resumed width=1024 height=768'):
            with self.subTest(marker=marker), self.assertRaises(ValueError): check(proof()+'\n'+marker)


if __name__ == '__main__': unittest.main()
