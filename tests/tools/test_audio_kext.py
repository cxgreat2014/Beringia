# SPDX-License-Identifier: GPL-2.0-only
"""macOS's sound driver, native/macos/kexts/BeringiaAudio (docs/superpowers/plans/2026-12-12-sound.md, Task 3): what can be checked
without building it for macOS."""
import os
import plistlib
import re
import unittest

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
KEXT = os.path.join(ROOT, "native/macos/kexts/BeringiaAudio")


def read(rel):
    with open(os.path.join(ROOT, rel), encoding="utf-8") as f:
        return f.read()


def body(text, head):
    start = text.index(head)
    return text[start:text.index("\n}\n", start)]


class TheDriver(unittest.TestCase):
    def setUp(self):
        self.src = read("native/macos/kexts/BeringiaAudio/BeringiaAudio.cpp")
        with open(os.path.join(KEXT, "Info.plist"), "rb") as f:
            self.plist = plistlib.load(f)

    def test_it_is_built_into_the_prelinked_kernel(self):
        line = re.findall(r'"(Beringia\w+)"', re.search(r"BERINGIA_KEXTS: \[&str; \d+\] = \[(.*?)\];", read("crates/cli/src/install/kc.rs"), re.S).group(1))
        self.assertIn("BeringiaAudio", line)
        self.assertTrue(os.access(os.path.join(KEXT, "build.sh"), os.X_OK))
        self.assertIn("[BeringiaAudio](BeringiaAudio/README.md)", read("native/macos/kexts/README.md"))

    def test_the_personality_names_the_classes_of_the_source(self):
        p = self.plist["IOKitPersonalities"]["BeringiaAudio"]
        self.assertEqual(p["IOClass"], "BeringiaAudio")
        self.assertEqual(p["IOUserClientClass"], "BeringiaAudioUserClient")
        self.assertIn("OSDefineMetaClassAndStructors(BeringiaAudio, IOService)", self.src)
        self.assertIn("OSDefineMetaClassAndStructors(BeringiaAudioUserClient, IOUserClient)", self.src)

    def test_the_call_and_the_frame_come_from_the_abi(self):
        self.assertIn("BERINGIA_CALL_AUDIO_WRITE", self.src)
        self.assertNotRegex(self.src, r"hostCall\(fHostCall,\s*48\b")
        self.assertIn("length % BERINGIA_AUDIO_FRAME_BYTES", body(self.src, "IOReturn BeringiaAudioUserClient::methodWrite("))

    def test_a_write_is_bounded_by_the_page_and_takes_no_descriptor(self):
        write = body(self.src, "IOReturn BeringiaAudioUserClient::methodWrite(")
        self.assertIn("length > pageBytes", write)
        self.assertIn("args->structureInputDescriptor", write)
        self.assertIn("constexpr uint32_t pageBytes = 4096;", self.src)

    def test_without_the_host_call_the_plugin_never_loads(self):
        start = body(self.src, "bool BeringiaAudio::start(")
        self.assertLess(start.index("BERINGIA_CALL_AUDIO_WRITE, 0, 0"), start.index("registerService()"))
        self.assertRegex(start, r"if \(probe < 0\) \{[^}]*return false;")

    def test_it_declares_its_kmod_info_for_the_kernel_collection(self):
        self.assertIn('KMOD_EXPLICIT_DECL(com.beringia.audio, "1.0.0"', self.src)
        self.assertEqual(self.plist["CFBundleIdentifier"], "com.beringia.audio")

    def test_one_client_and_a_close_resets_the_stream(self):
        self.assertIn("ok = !fClient;", body(self.src, "bool BeringiaAudio::attachClient("))
        detach = body(self.src, "void BeringiaAudio::detachClient(")
        self.assertIn("BERINGIA_CALL_AUDIO_WRITE, 0, 0", detach)
        self.assertIn("detachClient(this)", body(self.src, "IOReturn BeringiaAudioUserClient::clientClose("))


if __name__ == "__main__":
    unittest.main()
