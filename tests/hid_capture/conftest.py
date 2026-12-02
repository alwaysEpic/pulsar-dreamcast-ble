# SPDX-License-Identifier: GPL-3.0-or-later
"""Make ``hid_capture`` and ``stick_zero_analyze`` importable regardless of pytest's invocation directory.

The script imports ``hid`` lazily, inside the functions that open a device, so
the decoder half imports and tests fine under a bare interpreter.
"""
import importlib.util
import pathlib
import sys

_SCRIPTS = pathlib.Path(__file__).resolve().parents[2] / "scripts"


def _load(name):
    spec = importlib.util.spec_from_file_location(name, _SCRIPTS / f"{name}.py")
    module = importlib.util.module_from_spec(spec)
    sys.modules[name] = module
    spec.loader.exec_module(module)
    return module


hid_capture = _load("hid_capture")
# Standard library only; its hold arithmetic is tested beside the decoders.
stick_zero_analyze = _load("stick_zero_analyze")
