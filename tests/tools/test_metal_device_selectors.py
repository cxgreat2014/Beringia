# SPDX-License-Identifier: GPL-2.0-only
"""The CPU Metal device answers every way of asking for a pipeline state.

XcmBackendDevice is a subclass of Metal's own device class. A creation method it does not override is answered by the
base class, which hands the request to Apple's compiler; our functions mean nothing there, and the caller gets nil.
CoreAnimation asks with newComputePipelineStateWithDescriptor:error: and ends its process on nil ("Metal failed to
build compute pipeline"): in WindowServer that ended the login session at the first window that needed the pipeline
(run 20261212-133626)."""
import os
import re
import unittest

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
PLUGIN = os.path.join(ROOT, "native/macos/metal-plugin/XnuCpuMetalPlugin.mm")

# Each way a client can ask the device for a compute or render pipeline state: what the protocol declares, and the
# descriptor-and-error form of the compute one, which the base class also answers.
PIPELINE_STATE_SELECTORS = [
    "newComputePipelineStateWithFunction:error:",
    "newComputePipelineStateWithFunction:options:reflection:error:",
    "newComputePipelineStateWithFunction:completionHandler:",
    "newComputePipelineStateWithFunction:options:completionHandler:",
    "newComputePipelineStateWithDescriptor:error:",
    "newComputePipelineStateWithDescriptor:options:reflection:error:",
    "newComputePipelineStateWithDescriptor:completionHandler:",
    "newComputePipelineStateWithDescriptor:options:completionHandler:",
    "newRenderPipelineStateWithDescriptor:error:",
    "newRenderPipelineStateWithDescriptor:options:reflection:error:",
    "newRenderPipelineStateWithDescriptor:completionHandler:",
    "newRenderPipelineStateWithDescriptor:options:completionHandler:",
]


def device_entries():
    """selector -> (function, type encoding) of the table XcmBackendDevice's methods are added from."""
    src = open(PLUGIN, encoding="utf-8").read()
    start = src.index('objc_allocateClassPair(base, "XcmBackendDevice", 0)')
    table = src[src.index("static const Entry entries[] = {", start):]
    table = table[:table.index("\n        };")]
    return {m.group(1): (m.group(2), m.group(3))
            for m in re.finditer(r'\{"([^"]+)", \(IMP\)(\w+), "([^"]+)"\}', table)}


class PipelineStates(unittest.TestCase):
    def test_every_form_is_overridden(self):
        entries = device_entries()
        self.assertGreater(len(entries), 100)
        self.assertEqual([s for s in PIPELINE_STATE_SELECTORS if s not in entries], [])

    def test_the_type_encodings_have_one_argument_per_colon(self):
        for sel in PIPELINE_STATE_SELECTORS:
            fn, types = device_entries().get(sel, (None, None))
            if types is None:
                continue
            offsets = re.findall(r"\d+", types)
            self.assertEqual(len(offsets) - 3, sel.count(":"), (sel, types))  # total size, self, _cmd, then the arguments
            self.assertEqual(types[0], "v" if sel.endswith("completionHandler:") else "@", (sel, types))


if __name__ == "__main__":
    unittest.main()
