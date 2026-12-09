"""Kill the owned unshare wrapper's PID-namespace init, then let it reap."""

import os
import signal
import sys
import time

wrapper = int(sys.argv[1])
with open(f"/proc/{wrapper}/status", "rb") as status:
    assert b"PPid:\t" + sys.argv[2].encode() + b"\n" in status.read()
owner = os.pidfd_open(wrapper)
try:
    signal.pidfd_send_signal(owner, signal.SIGSTOP)
    try:
        # Freeze the wrapper before inspecting its only possible child. It
        # cannot fork a namespace init after the inspection or reap/reuse its
        # PID while we are opening the pidfd.
        while True:
            with open(f"/proc/{wrapper}/status", "rb") as status:
                state = next(line.split()[1] for line in status if line.startswith(b"State:"))
            if state in (b"T", b"Z"):
                break
            time.sleep(0.005)
        with open(f"/proc/{wrapper}/task/{wrapper}/children", "rb") as children:
            init = children.read().split()
        if init:
            pid, = init
            fd = os.pidfd_open(int(pid))
            try:
                signal.pidfd_send_signal(fd, signal.SIGKILL)
            except ProcessLookupError:
                pass
            finally:
                os.close(fd)
        elif state != b"Z":
            # Setup was stopped before the wrapper forked its first child.
            signal.pidfd_send_signal(owner, signal.SIGKILL)
    finally:
        try:
            signal.pidfd_send_signal(owner, signal.SIGCONT)
        except ProcessLookupError:
            pass
finally:
    os.close(owner)
