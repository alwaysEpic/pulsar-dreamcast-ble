# SPDX-License-Identifier: GPL-3.0-or-later
"""Make ``rumble_send`` importable regardless of pytest's invocation directory.

The script imports ``hid`` inside ``main``, so its report and address helpers
import and test under a bare interpreter.
"""
import importlib.util
import pathlib
import sys

_SCRIPT = pathlib.Path(__file__).resolve().parents[2] / "scripts" / "rumble_send.py"
_spec = importlib.util.spec_from_file_location("rumble_send", _SCRIPT)
rumble_send = importlib.util.module_from_spec(_spec)
sys.modules["rumble_send"] = rumble_send
_spec.loader.exec_module(rumble_send)
