"""Disposable SSH-agent fixture. Holds only run.py's generated key; no system service."""
import ctypes
from ctypes import wintypes
import struct
import threading
import uuid
import paramiko

def string(value):
    return struct.pack(">I", len(value)) + value

class Agent:
    def __init__(self, key):
        self.key = key
        self.signatures = 0
        self.name = r"\\.\pipe\porter-fixture-agent-" + uuid.uuid4().hex
        self.kernel = ctypes.WinDLL("kernel32", use_last_error=True)
        self.kernel.CreateNamedPipeW.argtypes = [wintypes.LPCWSTR,wintypes.DWORD,wintypes.DWORD,wintypes.DWORD,wintypes.DWORD,wintypes.DWORD,wintypes.DWORD,ctypes.c_void_p]
        self.kernel.CreateNamedPipeW.restype = wintypes.HANDLE
        for name in ("ConnectNamedPipe", "DisconnectNamedPipe", "CloseHandle"):
            getattr(self.kernel,name).restype = wintypes.BOOL
        self.kernel.ConnectNamedPipe.argtypes = [wintypes.HANDLE,ctypes.c_void_p]
        self.kernel.DisconnectNamedPipe.argtypes = [wintypes.HANDLE]
        self.kernel.CloseHandle.argtypes = [wintypes.HANDLE]
        for name in ("ReadFile", "WriteFile"):
            getattr(self.kernel,name).argtypes = [wintypes.HANDLE,ctypes.c_void_p,wintypes.DWORD,ctypes.POINTER(wintypes.DWORD),ctypes.c_void_p]
            getattr(self.kernel,name).restype = wintypes.BOOL
        self.handle = self.kernel.CreateNamedPipeW(self.name,3 | 0x80000,8,1,65536,65536,0,None)
        if self.handle == ctypes.c_void_p(-1).value:
            raise ctypes.WinError(ctypes.get_last_error())
        self.thread = threading.Thread(target=self.serve, daemon=True)
        self.thread.start()

    def read(self, size):
        result = b""
        while len(result) < size:
            buffer = ctypes.create_string_buffer(size-len(result))
            count = wintypes.DWORD()
            if not self.kernel.ReadFile(self.handle,buffer,len(buffer),ctypes.byref(count),None) or not count.value:
                raise EOFError()
            result += buffer.raw[:count.value]
        return result

    def serve(self):
        try:
            if not self.kernel.ConnectNamedPipe(self.handle,None) and ctypes.get_last_error()!=535:
                return
            while True:
                size = struct.unpack(">I",self.read(4))[0]
                if size > 1024*1024:
                    raise EOFError()
                packet = self.read(size)
                if packet[0] == 11:
                    reply = b"\x0c" + struct.pack(">I",1) + string(self.key.asbytes()) + string(b"porter disposable key")
                elif packet[0] == 13:
                    message = paramiko.Message(packet[1:])
                    public, payload, flags = message.get_binary(), message.get_binary(), message.get_int()
                    if public != self.key.asbytes():
                        reply = b"\x05"
                    else:
                        algorithm = "rsa-sha2-512" if flags & 4 else "rsa-sha2-256" if flags & 2 else "ssh-rsa"
                        signature = self.key.sign_ssh_data(payload,algorithm).asbytes()
                        reply = b"\x0e" + string(signature)
                        self.signatures += 1
                else:
                    reply = b"\x05"
                frame = string(reply)
                count = wintypes.DWORD()
                buffer = ctypes.create_string_buffer(frame)
                if not self.kernel.WriteFile(self.handle,buffer,len(frame),ctypes.byref(count),None):
                    raise EOFError()
        except EOFError:
            pass
        finally:
            self.kernel.DisconnectNamedPipe(self.handle)
            self.kernel.CloseHandle(self.handle)
