#!/usr/bin/env python3
"""Read-only tracer for the stock NVIDIA PMU command/message queues (GV100).

Polls the FB queues inside the PMU super-surface through BAR2 (sysfs
resource3, mapped read-only) and logs every element whose contents change.
It never writes to the device and never opens /dev/nvidia*.

  gv100_pmu_trace.py <bdf> <seconds> <out.jsonl> [--wait-ready]

--wait-ready: trace a stock re-initialisation from its first command. BAR2 is
not touched until BAR0 has first shown the GPU torn down (PMU halted or BAR2
unbound) and then shows a bound BAR2, a running PMU and a PMU message posted
(the INIT message lives in the super-surface, so the surface is mapped).
"""
import json
import mmap
import os
import struct
import sys
import time

SS_BASE = 0x8000
ELEM = 0x800
QUEUES = (("H", 0x200, 16), ("L", 0x8200, 16))
MSGQ = (0x10200, 16, 0x40)
HEAD_WORDS = 12
PBUS_BAR2_BLOCK = 0x1714
PMU_CPUCTL = 0x10A100
MSGQ_HEAD = 0x10A4C8
MSGQ_TAIL = 0x10A4CC
VID_PWM_PERIOD = 0x20340
VID_PWM_DUTY = 0x20344


def map_ro(bdf, res):
    fd = os.open("/sys/bus/pci/devices/%s/%s" % (bdf, res), os.O_RDONLY)
    size = os.fstat(fd).st_size
    m = mmap.mmap(fd, size, mmap.MAP_SHARED, mmap.PROT_READ)
    os.close(fd)
    return m


def r32(m, off):
    return struct.unpack_from("<I", m, off)[0]


def blob(m, off, length):
    return b"".join(struct.pack("<I", r32(m, off + i)) for i in range(0, length, 4))


def main():
    bdf, seconds, out = sys.argv[1], float(sys.argv[2]), sys.argv[3]
    wait_ready = "--wait-ready" in sys.argv
    t0 = time.time()
    log = open(out, "w")

    def emit(rec):
        rec["t"] = round(time.time() - t0, 5)
        log.write(json.dumps(rec) + "\n")

    bar0 = map_ro(bdf, "resource0")

    def bar0_state():
        return (r32(bar0, PBUS_BAR2_BLOCK), r32(bar0, PMU_CPUCTL), r32(bar0, MSGQ_HEAD), r32(bar0, MSGQ_TAIL))

    if wait_ready:
        # Phase A touches only PBUS (always alive): wait for the BAR2 block to be
        # seen unbound, then bound again. Phase B samples the PMU slowly, so a PMU
        # still held in reset is read as rarely as possible.
        seen_down = False
        ready = False
        last_block = None
        while time.time() - t0 < seconds:
            block = r32(bar0, PBUS_BAR2_BLOCK)
            if block != last_block:
                emit({"q": "R", "bar2_block": block})
                last_block = block
            bound = bool(block & 0x80000000) and bool(block & 0x0FFFFFFF)
            if not bound:
                seen_down = True
            elif seen_down:
                break
            time.sleep(0.0005)
        log.flush()
        state = None
        while seen_down and time.time() - t0 < seconds:
            cpuctl = r32(bar0, PMU_CPUCTL)
            bad = cpuctl == 0xFFFFFFFF or (cpuctl & 0xFFF00000) == 0xBAD00000
            head = tail = 0
            if not bad and not cpuctl & 0x10:
                head, tail = r32(bar0, MSGQ_HEAD), r32(bar0, MSGQ_TAIL)
            now = (cpuctl & ~0x20, head, tail)
            if now != state:
                emit({"q": "R", "cpuctl": cpuctl, "msg_head": head, "msg_tail": tail})
                state = now
            if head or tail:
                ready = True
                break
            time.sleep(0.005)
        emit({"q": "R", "ready": ready, "seen_down": seen_down})
        log.flush()
        if not ready:
            log.close()
            print(json.dumps({"bdf": bdf, "ready": False, "out": out}))
            return

    m = map_ro(bdf, "resource3")
    last = {}
    sweeps = 0
    pwm = None
    next_pwm = 0.0
    while time.time() - t0 < seconds:
        for name, base, count in QUEUES:
            for i in range(count):
                off = SS_BASE + base + i * ELEM
                head = tuple(r32(m, off + 4 * k) for k in range(HEAD_WORDS))
                if last.get((name, i)) == head:
                    continue
                last[(name, i)] = head
                heap = head[1] & 0xFFFF
                length = min(ELEM, max(0x100, (heap + 0x43) & ~3))
                emit({"q": name, "i": i, "hex": blob(m, off, length).hex()})
        base, count, stride = MSGQ
        for i in range(count):
            off = SS_BASE + base + i * stride
            head = tuple(r32(m, off + 4 * k) for k in range(8))
            if last.get(("M", i)) == head:
                continue
            last[("M", i)] = head
            emit({"q": "M", "i": i, "hex": blob(m, off, stride).hex()})
        now = time.time()
        if now >= next_pwm:
            next_pwm = now + 0.01
            cur = (r32(bar0, VID_PWM_PERIOD), r32(bar0, VID_PWM_DUTY), r32(bar0, PMU_CPUCTL) & 0x10)
            if cur != pwm:
                pwm = cur
                emit({"q": "V", "period": cur[0], "duty": cur[1], "cpuctl": cur[2]})
        sweeps += 1
    emit({"q": "E", "sweeps": sweeps})
    log.close()
    print(json.dumps({"bdf": bdf, "sweeps": sweeps, "seconds": round(time.time() - t0, 2), "out": out}))


if __name__ == "__main__":
    main()
