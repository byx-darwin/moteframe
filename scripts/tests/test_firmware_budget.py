import unittest

from devices.scripts.firmware_budget import check_budget


class BudgetTest(unittest.TestCase):
    def test_absolute_and_relative_limits(self):
        ref = (100, 40)
        check_budget((104, 42), ref, (105, 42), (4, 4))
        for sample in [(105, 42), (104, 43)]:
            with self.assertRaises(ValueError):
                check_budget(sample, ref, (105, 42), (4, 4))

    def test_invalid_input_is_not_a_pass(self):
        for pair in ((), (12,), (-1, 0), (False, 10), (0, 1.0), (0, 1, 2)):
            with self.assertRaises(ValueError):
                check_budget(pair, (100, 20), (110, 22), (20, 10))

    def test_growth_is_checked_for_each_dimension(self):
        for candidate in ((111, 8), (5, 23)):
            with self.assertRaises(ValueError):
                check_budget(candidate, (100, 20), (200, 40), (10, 2))

    def test_missing_service_and_partial_combination_are_rejected(self):
        from unittest.mock import patch
        from devices.scripts.firmware_budget import matrix

        # Off, three singles, three pairs, then all. Independently break
        # the minimum for each selection without weakening the earlier ones.
        minimum = (12, 20, 44, 28, 52, 36, 60, 68)
        for missing in range(1, len(minimum)):
            images = [dict(load=644, static=n - (i == missing), runtime="bare")
                      for i, n in enumerate(minimum)]
            with self.subTest(missing=missing), patch("devices.scripts.firmware_budget.build", side_effect=images) as build:
                with self.assertRaisesRegex(ValueError, "missing service"):
                    list(matrix(["fr8026d"], None))
                self.assertEqual(build.call_count, missing+1)

    def test_unaccounted_ram_is_rejected(self):
        from devices.scripts.firmware_budget import check_ram_sections
        from types import SimpleNamespace

        def section(name, flags):
            return SimpleNamespace(name=name, header={"sh_flags": flags, "sh_size": 4})

        check_ram_sections([section(".text", 6), section(".data", 3)])
        with self.assertRaisesRegex(ValueError, "unbudgeted"):
            check_ram_sections([section(".other_ram", 3)])
