# SPDX-License-Identifier: GPL-3.0-or-later
import ctypes as c
import os

class Instruction(c.Structure):
    _fields_ = [("code", c.c_uint16), ("jt", c.c_uint8),
                ("jf", c.c_uint8), ("k", c.c_uint32)]

class Program(c.Structure):
    _fields_ = [("len", c.c_uint16), ("filter", c.POINTER(Instruction))]

instructions = (Instruction * 1)((6, 0, 0, 0x7fff0000))
program = Program(1, instructions)
libc = c.CDLL(None, use_errno=True)
def result(name, value):
    print(name, value, c.get_errno() if value == -1 else 0,
          os.strerror(c.get_errno()) if value == -1 else "")
result("close_range CLOEXEC", libc.syscall(436, 3, c.c_uint(0xffffffff), 4))
result("PR_SET_NO_NEW_PRIVS", libc.prctl(38, 1, 0, 0, 0))
result("PR_SET_SECCOMP allow-all", libc.prctl(22, 2, c.byref(program), 0, 0))
result("seccomp allow-all", libc.syscall(317 if os.uname().machine == "x86_64" else 277, 1, 0, c.byref(program)))
