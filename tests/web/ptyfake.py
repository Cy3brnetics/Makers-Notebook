"""A fake serial device on a pty for the server's serial proxy test.

Prints the slave path, then sends `t:<n>` every 100 ms and answers each
received line with `ECHO <line>`.
"""
import os
import select
import sys
import time
import tty

master, slave = os.openpty()
tty.setraw(slave)
print(os.ttyname(slave), flush=True)
n = 0
buf = b""
last = 0.0
while True:
    r, _, _ = select.select([master], [], [], 0.05)
    if r:
        try:
            buf += os.read(master, 1024)
        except OSError:
            time.sleep(0.05)
        while b"\n" in buf:
            line, buf = buf.split(b"\n", 1)
            os.write(master, b"ECHO " + line.strip(b"\r") + b"\n")
    if time.time() - last > 0.1:
        last = time.time()
        os.write(master, f"t:{n}\n".encode())
        n += 1
    if os.getppid() == 1:
        sys.exit(0)
