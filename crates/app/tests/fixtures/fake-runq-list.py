# SPDX-License-Identifier: GPL-2.0-only
# Stands in for r0/runq-list.py in tests/wsl.rs: prints what it printed (runq-list.json beside it).
import os
print(open(os.path.join(os.path.dirname(os.path.abspath(__file__)), "runq-list.json")).read())
