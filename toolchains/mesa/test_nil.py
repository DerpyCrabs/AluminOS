import unittest
from target_nil import adapt_nil


class NilAdaptation(unittest.TestCase):
    def test_preserves_license_and_maps_only_platform_services(self):
        text = ('// SPDX-License-Identifier: MIT\nuse std::panic;\n'
                'fn size(x: u32) -> u32 { std::cmp::max(1, x) }\n')
        result = adapt_nil(text)
        self.assertIn('// SPDX-License-Identifier: MIT', result)
        self.assertIn('use crate::runtime::panic;', result)
        self.assertIn('core::cmp::max(1, x)', result)

    def test_round_uses_native_libm_without_changing_clamping(self):
        result = adapt_nil('// SPDX-License-Identifier: MIT\nscaled.clamp(0.0, scaled_max).round() as u32')
        self.assertIn('unsafe { crate::runtime::roundf(scaled.clamp(0.0, scaled_max)) } as u32', result)

    def test_unknown_runtime_and_non_mit_source_fail_closed(self):
        for text in ('use std::mem;', '// SPDX-License-Identifier: GPL-2.0\n',
                     '// SPDX-License-Identifier: MIT\nuse std::thread;'):
            with self.assertRaises(ValueError):
                adapt_nil(text)
