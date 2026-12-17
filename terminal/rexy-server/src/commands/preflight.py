"""Drain both streams inside the development guest without closing the child's pipes."""
import os
import selectors
import subprocess
import sys

limit = 32768
marker = b"[earlier output omitted]\n"
with subprocess.Popen(sys.argv[1:], stdout=subprocess.PIPE, stderr=subprocess.PIPE) as child:
    with selectors.DefaultSelector() as streams:
        streams.register(child.stdout, selectors.EVENT_READ)
        streams.register(child.stderr, selectors.EVENT_READ)
        tails = {child.stdout: bytearray(), child.stderr: bytearray()}
        while streams.get_map():
            for key, _ in streams.select():
                block = os.read(key.fd, limit)
                tail = tails[key.fileobj]
                if block:
                    tail.extend(block)
                    del tail[:-(limit + 1)]
                else:
                    streams.unregister(key.fileobj)
    status = child.wait()
    # Leave room for the guest result header in the serial transport. Give
    # either stream the unused part of the other half of the budget.
    for stream, output, other in ((child.stdout, sys.stdout, child.stderr),
                                  (child.stderr, sys.stderr, child.stdout)):
        budget = limit - min(limit // 2, len(tails[other]))
        tail = tails[stream]
        if len(tail) > budget:
            output.buffer.write(marker)
            tail = tail[len(marker) - budget:]
        output.buffer.write(tail)
sys.exit(status if status >= 0 else 128 - status)
