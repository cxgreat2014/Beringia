#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Run the QPC-triggered VAIL producer against the native flip presenter."""
import argparse
import pathlib
import subprocess
import sys
import uuid


def launch(command):
    return subprocess.Popen(command, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
                            text=True, encoding="utf-8", errors="replace")


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--viewer", required=True)
    parser.add_argument("--writer", required=True, help="Linux vail-pool-write path in the user distro")
    parser.add_argument("--out", required=True)
    parser.add_argument("--vm", required=True)
    parser.add_argument("--distro", default="Ubuntu-24.04")
    parser.add_argument("--port", type=int, default=47839)
    parser.add_argument("--seconds", type=int, default=30)
    parser.add_argument("--slots", type=int, default=2)
    args = parser.parse_args()
    if args.seconds < 1 or args.seconds > 1800 or args.slots < 1 or args.slots > 4:
        parser.error("seconds must be 1..1800 and slots must be 1..4")
    out = pathlib.Path(args.out)
    out.mkdir(parents=True, exist_ok=False)
    guid = "{" + str(uuid.uuid4()) + "}"
    object_path = f"WSL\\{args.vm}\\wslg\\{guid}"
    system_writer = "/mnt/wslg/distro" + args.writer
    producer_command = [
        "wsl.exe", "--system", "-d", args.distro, "-u", "wslg", "--", system_writer,
        "/mnt/shared_memory", guid, str(args.slots), str(args.port),
    ]
    viewer_command = [
        args.viewer, "--seconds", str(args.seconds), "--refresh", "144",
        "--vail", object_path, "--vail-control", str(args.port), "--vm", args.vm,
    ]
    producer_output = viewer_output = ""
    producer_code = viewer_code = None
    producer = launch(producer_command)
    try:
        producer_output = producer.stdout.readline()
        if not producer_output.startswith("VAIL_POOL_READY"):
            raise RuntimeError("producer did not become ready")
        try:
            completed = subprocess.run(viewer_command, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
                                       text=True, encoding="utf-8", errors="replace",
                                       timeout=args.seconds + 40)
            viewer_output = completed.stdout
            viewer_code = completed.returncode
        except subprocess.TimeoutExpired as error:
            viewer_output = (error.stdout or "") + "\nviewer timeout\n"
    except Exception as error:
        viewer_output += f"test orchestration error: {error}\n"
    try:
        remaining, _ = producer.communicate(timeout=45)
        producer_output += remaining
        producer_code = producer.returncode
    except subprocess.TimeoutExpired:
        producer_output += "\nproducer did not exit before the test timeout\n"
    report = (
        f"producer command: {producer_command!r}\nviewer command: {viewer_command!r}\n"
        f"producer exit: {producer_code}\nviewer exit: {viewer_code}\n"
        f"--- producer ---\n{producer_output}\n--- viewer ---\n{viewer_output}"
    )
    (out / "present.log").write_text(report, encoding="utf-8")
    for output in (producer_output, viewer_output):
        for line in output.splitlines():
            if line.startswith(("VAIL_POOL_DONE", "winview: RESULT", "winview: VAIL")):
                print(line)
    print(f"PRESENT_TEST_OUT {out}")
    failed = producer_code != 0 or viewer_code != 0 or "ACK failures 0" not in viewer_output
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
