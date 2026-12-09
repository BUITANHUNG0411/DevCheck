"""Offline regressions for the TASK-024 R6 now-playing check (BL-073)."""

from importlib import import_module
import sys
import unittest

sys.dont_write_bytecode = True
task = import_module("task-024-native")


class NowPlayingCardTests(unittest.TestCase):
    def test_error_label_on_the_card_fails_even_with_other_text(self):
        with self.assertRaisesRegex(RuntimeError, "error state"):
            task.now_playing_resolved("Error\nCould not read playback", "", True)

    def test_error_text_without_error_label_is_not_accepted_as_a_state(self):
        with self.assertRaisesRegex(RuntimeError, "no resolved state"):
            task.now_playing_resolved("Error", "", False)

    def test_loading_card_fails(self):
        with self.assertRaisesRegex(RuntimeError, "no resolved state"):
            task.now_playing_resolved("Loading playback state…", "", False)

    def test_resolved_states_pass(self):
        self.assertEqual(task.now_playing_resolved("No active player", "", False), "No active player")
        self.assertEqual(task.now_playing_resolved("Song · Artist · Player · playing", " Song ", False), "Song")


if __name__ == "__main__":
    unittest.main()
