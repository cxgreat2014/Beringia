#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Run the B6 VAIL slot-depth/backpressure matrix without per-frame disk logging."""
import argparse
import itertools
import pathlib
import subprocess
import sys
import uuid


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--reader", required=True)
    parser.add_argument("--writer", default="/mnt/wslg/beringia-vail-pool-write")
    parser.add_argument("--out", required=True)
    parser.add_argument("--vm", required=True)
    parser.add_argument("--distro", default="Ubuntu-24.04")
    parser.add_argument("--port", type=int, default=47839)
    parser.add_argument("--seconds", type=int, default=10)
    parser.add_argument("--slots", default="1,2,3,4")
    parser.add_argument("--delays", default="0,5")
    parser.add_argument("--ack-modes", default="normal")
    args = parser.parse_args()
    slot_values = [int(value) for value in args.slots.split(",")]
    delay_values = [int(value) for value in args.delays.split(",")]
    ack_values = args.ack_modes.split(",")
    out = pathlib.Path(args.out)
    out.mkdir(parents=True, exist_ok=False)
    summary_path = out / "summary.txt"
    failed = False
    for ack_mode, delay, slots in itertools.product(ack_values, delay_values, slot_values):
            case = f"slots-{slots}-delay-{delay}-ack-{ack_mode}"
            guid = "{" + str(uuid.uuid4()) + "}"
            object_path = f"WSL\\{args.vm}\\wslg\\{guid}"
            producer_command = [
                "wsl.exe", "--system", "-d", args.distro, "-u", "wslg", "--", args.writer,
                "/mnt/shared_memory", guid, str(slots), str(args.port),
            ]
            reader_command = [
                args.reader, object_path, str(slots), str(args.seconds), "144", args.vm,
                str(args.port), str(delay), ack_mode,
            ]
            print(f"CASE {case} {guid}", flush=True)
            producer = subprocess.Popen(
                producer_command,
                stdout=subprocess.PIPE,
                stderr=subprocess.STDOUT,
                text=True,
                encoding="utf-8",
                errors="replace",
            )
            first = producer.stdout.readline()
            producer_output = first
            reader_output = ""
            reader_code = None
            if not first.startswith("VAIL_POOL_READY"):
                failed = True
                reader_output = "producer did not become ready\n"
            else:
                try:
                    completed = subprocess.run(
                        reader_command,
                        stdout=subprocess.PIPE,
                        stderr=subprocess.STDOUT,
                        text=True,
                        encoding="utf-8",
                        errors="replace",
                        timeout=args.seconds + 35,
                    )
                    reader_output = completed.stdout
                    reader_code = completed.returncode
                except subprocess.TimeoutExpired as error:
                    failed = True
                    reader_output = (error.stdout or "") + "\nreader timeout\n"
            try:
                remaining, _ = producer.communicate(timeout=40)
                producer_output += remaining
            except subprocess.TimeoutExpired:
                failed = True
                producer_output += "\nproducer did not exit within 40 s\n"
            producer_code = producer.poll()
            if reader_code != 0 or producer_code != 0:
                failed = True
            case_log = out / f"{case}.log"
            case_log.write_text(
                f"producer command: {producer_command!r}\nreader command: {reader_command!r}\n"
                f"reader exit: {reader_code}\nproducer exit: {producer_code}\n"
                f"--- producer ---\n{producer_output}\n--- reader ---\n{reader_output}",
                encoding="utf-8",
            )
            lines = [
                line for line in reader_output.splitlines()
                if line.startswith(("VAIL_POOL_DONE", "VAIL_POOL_AGE_MS", "VAIL_POOL_SCAN_MS"))
            ]
            producer_lines = [line for line in producer_output.splitlines() if line.startswith("VAIL_POOL_DONE")]
            summary = f"{case}: reader={reader_code} producer={producer_code}\n" + "\n".join(lines + producer_lines)
            print(summary, flush=True)
            with summary_path.open("a", encoding="utf-8") as summary_file:
                summary_file.write(summary + "\n\n")
    print(f"MATRIX_OUT {out}", flush=True)
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
