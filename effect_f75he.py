"""Set the built-in lighting effect of an AULA F75 HE over its 2.4 GHz dongle.

The only write command used is 0x23 (16-byte lighting block).
Usage: effect_f75he.py <hid instance id> <mode> <rrggbb> <brightness 0-5> <speed 0-5> <direction> <color mode 0|1>
"""
import ctypes as C
import json
import sys
import time
from ctypes import wintypes as W

READ_ONLY = {0x10: 56, 0x13: 16, 0x14: 504}
FRAME, CHUNK, TIMEOUT_MS = 32, 24, 700

k = C.WinDLL("kernel32", use_last_error=True)


class OVERLAPPED(C.Structure):
    _fields_ = [("Internal", C.c_size_t), ("InternalHigh", C.c_size_t),
                ("Offset", W.DWORD), ("OffsetHigh", W.DWORD), ("hEvent", W.HANDLE)]


k.CreateFileW.restype = W.HANDLE
k.CreateFileW.argtypes = [W.LPCWSTR, W.DWORD, W.DWORD, C.c_void_p, W.DWORD, W.DWORD, W.HANDLE]
k.CreateEventW.restype = W.HANDLE
k.CreateEventW.argtypes = [C.c_void_p, W.BOOL, W.BOOL, W.LPCWSTR]
for f in (k.ReadFile, k.WriteFile):
    f.argtypes = [W.HANDLE, C.c_void_p, W.DWORD, C.c_void_p, C.POINTER(OVERLAPPED)]
k.WaitForSingleObject.argtypes = [W.HANDLE, W.DWORD]
k.GetOverlappedResult.argtypes = [W.HANDLE, C.POINTER(OVERLAPPED), C.POINTER(W.DWORD), W.BOOL]
k.CancelIoEx.argtypes = [W.HANDLE, C.POINTER(OVERLAPPED)]
k.CloseHandle.argtypes = [W.HANDLE]


def transfer(fn, h, buf, ms):
    ov = OVERLAPPED(hEvent=k.CreateEventW(None, True, False, None))
    n = W.DWORD()
    try:
        if not fn(h, buf, len(buf), None, C.byref(ov)) and C.get_last_error() != 997:
            raise C.WinError(C.get_last_error())
        if k.WaitForSingleObject(ov.hEvent, ms) != 0:
            k.CancelIoEx(h, C.byref(ov))
            # Wait for the cancel so the kernel stops using buf.
            if not k.GetOverlappedResult(h, C.byref(ov), C.byref(n), True):
                return None
            return n.value
        if not k.GetOverlappedResult(h, C.byref(ov), C.byref(n), True):
            raise C.WinError(C.get_last_error())
        return n.value
    finally:
        k.CloseHandle(ov.hEvent)


def read_chunk(h, cmd, off, count, last):
    frame = bytes([0xAA, cmd, count, off & 255, off >> 8, 0, int(last), 0]).ljust(FRAME, b"\0")
    for _ in range(3):
        if transfer(k.WriteFile, h, C.create_string_buffer(b"\0" + frame, FRAME + 1), 1000) is None:
            continue
        end = time.monotonic() + TIMEOUT_MS / 1000
        while (left := end - time.monotonic()) > 0:
            buf = C.create_string_buffer(FRAME + 1)
            if transfer(k.ReadFile, h, buf, int(left * 1000) + 1) is None:
                break
            p = buf.raw[1:]
            if p[0] == 0x55 and p[1] & 0x7F == cmd and p[3] | p[4] << 8 == off and p[2] >= count:
                return p[8:8 + count]
    raise TimeoutError(f"no reply to read 0x{cmd:02x} at offset {off}")


def read_table(h, cmd):
    total, out = READ_ONLY[cmd], b""
    while len(out) < total:
        count = min(CHUNK, total - len(out))
        out += read_chunk(h, cmd, len(out), count, len(out) + count >= total)
    return out


def write_light(h, block):
    frame = bytes([0xAA, 0x23, 16, 0, 0, 0, 1, 0]) + block
    for _ in range(3):
        if transfer(k.WriteFile, h, C.create_string_buffer(b"\0" + frame.ljust(FRAME, b"\0"), FRAME + 1), 1000) is None:
            continue
        end = time.monotonic() + TIMEOUT_MS / 1000
        while (left := end - time.monotonic()) > 0:
            buf = C.create_string_buffer(FRAME + 1)
            if transfer(k.ReadFile, h, buf, int(left * 1000) + 1) is None:
                break
            if buf.raw[1] == 0x55 and buf.raw[2] & 0x7F == 0x23:
                return
    raise TimeoutError("lighting write was not acknowledged")


def main():
    mode, rgb = int(sys.argv[2]), bytes.fromhex(sys.argv[3])
    bright, speed, direction, cmode = map(int, sys.argv[4:8])
    assert 0 <= mode <= 20 and len(rgb) == 3 and 0 <= bright <= 5 and 0 <= speed <= 5
    assert 0 <= direction <= 7 and cmode in (0, 1)
    path = "\\\\?\\" + sys.argv[1].replace("\\", "#") + "#{4d1e55b2-f16f-11cf-88cb-001111000030}"
    h = k.CreateFileW(path, 0xC0000000, 3, None, 3, 0x40000000, None)
    if h in (None, C.c_void_p(-1).value):
        raise C.WinError(C.get_last_error())
    try:
        info = read_table(h, 0x10)
        if info[4:8] != bytes.fromhex("a6382927"):
            raise SystemExit("not an F75 HE, nothing written")
        print("before", read_table(h, 0x13).hex(" "))
        block = bytes([mode, *rgb, 255, 0, 0, 0, cmode, bright, speed, direction, 0, 0, 0xAA, 0x55])
        write_light(h, block)
        time.sleep(0.3)
        after = read_table(h, 0x13)
        print("after ", after.hex(" "))
        print("match:", after[:4] == block[:4] and after[8:12] == block[8:12])
    finally:
        k.CloseHandle(h)


main()
