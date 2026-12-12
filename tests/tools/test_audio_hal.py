# SPDX-License-Identifier: GPL-2.0-only
"""macOS's sound card, tools/audio/hal (docs/superpowers/plans/2026-12-12-sound.md, Task 4): its arithmetic run on Linux
(halcore.h), and what can be checked of the plug-in without macOS."""
import os
import plistlib
import re
import shutil
import subprocess
import tempfile
import unittest

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
HAL = os.path.join(ROOT, "tools/audio/hal")


def read(rel):
    with open(os.path.join(ROOT, rel), encoding="utf-8") as f:
        return f.read()


def body(text, head):
    start = text.index(head)
    return text[start:text.index("\n}\n", start)]


HARNESS = r"""
#include <stdio.h>
#include "halcore.h"
int main(void)
{
	float in[4] = { 1.0f, -0.5f, 0.25f, 1.0f }, out[4];
	double s, prev = -1; uint64_t h, prevh = 0; int ok = 1;
	printf("gain %.4f %.4f %.4f %.4f\n", hal_gain(0.0, 0), hal_gain(0.5, 0), hal_gain(1.0, 0), hal_gain(1.0, 1));
	printf("db %.1f %.1f %.1f scalar %.3f %.3f\n", hal_scalar_to_db(0.0), hal_scalar_to_db(0.5), hal_scalar_to_db(1.0),
	    hal_db_to_scalar(-32.0), hal_db_to_scalar(-100.0));
	hal_apply_gain(out, in, 4, hal_gain(1.0, 1));
	printf("muted %g %g %g %g\n", out[0], out[1], out[2], out[3]);
	hal_apply_gain(out, in, 4, hal_gain(1.0, 0));
	printf("full %g %g %g %g\n", out[0], out[1], out[2], out[3]);
	/* 41.6667 ticks a frame (1 GHz host clock); a zero time stamp every 16384 frames */
	for (uint64_t now = 1000; now < 1000 + 5000000000ull; now += 7777777) {
		hal_zero_time(1000, 1e9 / 48000.0, now, &s, &h);
		if (s < prev || h < prevh || h > now || ((uint64_t)s % 16384) != 0) ok = 0;
		if (s != prev && prev >= 0 && s - prev != 16384) ok = 0;
		prev = s; prevh = h;
	}
	hal_zero_time(1000, 1e9 / 48000.0, 1000 + 1000000000ull, &s, &h);
	printf("clock ok %d; after 1 s: sample %.0f host %llu\n", ok, s, (unsigned long long)h);
	return 0;
}
"""


class TheArithmetic(unittest.TestCase):
    @unittest.skipUnless(shutil.which("cc"), "no cc")
    def test_volume_mute_and_the_clock(self):
        with tempfile.TemporaryDirectory() as d:
            src = os.path.join(d, "hal.c")
            with open(src, "w") as f:
                f.write(HARNESS)
            exe = os.path.join(d, "hal")
            subprocess.run(["cc", "-Wall", "-Werror", "-O1", "-I", HAL, "-o", exe, src, "-lm"], check=True)
            out = subprocess.run([exe], check=True, capture_output=True, text=True).stdout.splitlines()
        self.assertEqual(out, [
            "gain 0.0000 0.0251 1.0000 0.0000",
            "db -64.0 -32.0 0.0 scalar 0.500 0.000",
            "muted 0 -0 0 0",
            "full 1 -0.5 0.25 1",
            "clock ok 1; after 1 s: sample 32768 host 682667666",
        ])


class ThePlugIn(unittest.TestCase):
    def setUp(self):
        self.src = read("tools/audio/hal/BeringiaAudioPlugIn.c")
        with open(os.path.join(HAL, "Info.plist"), "rb") as f:
            self.plist = plistlib.load(f)

    def test_the_info_plist_makes_it_a_hal_plugin_that_loads_with_the_driver(self):
        p = self.plist
        self.assertEqual(p["AudioServerPlugIn_IOKitUserClients"], ["BeringiaAudioUserClient"])
        self.assertEqual(p["AudioServerPlugIn_LoadingConditions"], {"IOService Matching": [{"IOProviderClass": "BeringiaAudio"}]})
        factories = p["CFPlugInFactories"]
        self.assertEqual(list(factories.values()), ["BeringiaAudio_Create"])
        self.assertEqual(p["CFPlugInTypes"], {"443ABAB8-E7B3-491A-B985-BEB9187030DB": list(factories)})
        self.assertIn("void *BeringiaAudio_Create(", self.src)
        self.assertEqual(p["CFBundleExecutable"], "BeringiaAudio")

    def test_the_user_client_and_its_methods_are_the_kexts(self):
        kext = read("native/macos/kexts/BeringiaAudio/BeringiaAudio.cpp")
        self.assertIn('IOServiceMatching("BeringiaAudio")', self.src)
        self.assertIn("{ &BeringiaAudioUserClient::methodWrite,", kext)
        self.assertRegex(self.src, r"#define METHOD_WRITE\s+0\b")
        self.assertRegex(self.src, r"#define METHOD_RESET\s+1\b")
        self.assertIn("4096", self.src)

    def test_the_driver_is_called_only_between_start_and_stop(self):
        calls = [m.start() for m in re.finditer(r"IOConnectCallMethod\(", self.src)]
        self.assertTrue(calls)
        for head in ("static OSStatus hal_start_io(", "static OSStatus hal_stop_io(", "static OSStatus hal_do_io("):
            self.assertIn(head, self.src)
        do_io = body(self.src, "static OSStatus hal_do_io(")
        self.assertIn("kAudioServerPlugInIOOperationWriteMix", do_io)
        self.assertIn("g.connection", do_io)
        self.assertIn("g.connection = IO_OBJECT_NULL;", body(self.src, "static void driver_close("))

    def test_the_properties_coreaudio_asks_of_a_device_are_there(self):
        # Apple's AudioServerPlugIn.h / AudioHardwareBase.h: the plug-in's box and clock lists, the device's channel
        # layout; run 20261212-181927: CoreAudio refused the device after a property it asked for was missing
        for sel in ("kAudioPlugInPropertyBoxList", "kAudioPlugInPropertyClockDeviceList", "kAudioPlugInPropertyTranslateUIDToBox",
                    "kAudioDevicePropertyPreferredChannelLayout", "kAudioObjectPropertyCustomPropertyInfoList",
                    "kAudioDevicePropertyClockAlgorithm", "kAudioDevicePropertyConfigurationApplication"):
            self.assertIn(sel, self.src)

    def test_the_devices_input_streams_are_an_empty_list_not_a_missing_property(self):
        empty = body(self.src, "static bool empty_list(")
        self.assertIn("a->mScope == kAudioObjectPropertyScopeInput", empty)
        self.assertIn("kAudioDevicePropertyStreams", empty)

    def test_a_missing_property_is_logged_in_public(self):
        self.assertIn('unknown("GetPropertyDataSize", obj, a);', self.src)
        self.assertIn("%{public}s: object %u has no property", self.src)

    def test_the_format_is_the_abis(self):
        self.assertIn('#include "beringia/abi.h"', self.src)
        self.assertIn("BERINGIA_AUDIO_RATE", self.src)
        self.assertIn("kAudioFormatFlagIsFloat", self.src)


if __name__ == "__main__":
    unittest.main()
