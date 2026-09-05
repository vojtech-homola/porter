"""Required Windows OpenSSH integration tests against disposable in-process SSH servers.
No OS accounts, production remotes, agent keys, or user known_hosts are used.
Run: python tools/integration/run.py --driver target/debug/porter-integration.exe
"""
import argparse
import pathlib
import socket
import subprocess
import tempfile
import threading
import os
import time
import logging
import json
from agent import Agent
import paramiko

PASSWORD = "  fixture password  "

def listener():
    sock = socket.socket()
    sock.bind(("127.0.0.1", 0))
    sock.listen()
    return sock

def free_port():
    with listener() as sock:
        return sock.getsockname()[1]

def echo(sock):
    while True:
        try:
            conn, _ = sock.accept()
        except OSError:
            return
        def serve(conn):
            with conn:
                while data := conn.recv(4096):
                    conn.sendall(data)
        threading.Thread(target=serve, args=(conn,), daemon=True).start()

class Server(paramiko.ServerInterface):
    def __init__(self, identity, mode):
        self.identity, self.mode = identity, mode
        self.destinations = {}
    def get_allowed_auths(self, username):
        return "publickey" if self.mode in ("key", "agent") else "password"
    def check_auth_password(self, username, password):
        return paramiko.AUTH_SUCCESSFUL if username == "fixture" and password == PASSWORD else paramiko.AUTH_FAILED
    def check_auth_publickey(self, username, key):
        return paramiko.AUTH_SUCCESSFUL if username == "fixture" and key == self.identity else paramiko.AUTH_FAILED
    def check_channel_direct_tcpip_request(self, chanid, origin, destination):
        if destination[0] != "127.0.0.1":
            return paramiko.OPEN_FAILED_ADMINISTRATIVELY_PROHIBITED
        self.destinations[chanid] = destination
        return paramiko.OPEN_SUCCEEDED

def relay(channel, destination):
    try:
        upstream = socket.create_connection(destination, 3)
    except OSError:
        channel.close()
        return
    def copy(source, target):
        try:
            while data := source.recv(4096):
                target.sendall(data)
        except (OSError, EOFError):
            pass
        finally:
            source.close()
            target.close()
    threading.Thread(target=copy, args=(channel, upstream), daemon=True).start()
    copy(upstream, channel)

def ssh_server(sock, host_key, identity, mode, transports):
    def serve(conn):
        transport = paramiko.Transport(conn)
        transports.append(transport)
        if mode == "reconnect" and len(transports) == 1:
            def interrupt_first():
                deadline = time.monotonic() + 15
                while not transport.is_authenticated() and time.monotonic() < deadline:
                    time.sleep(0.05)
                time.sleep(1)
                transport.close()
            threading.Thread(target=interrupt_first, daemon=True).start()
        transport.add_server_key(host_key)
        server = Server(identity, mode)
        try:
            transport.start_server(server=server)
            while transport.is_active():
                channel = transport.accept(1)
                if channel:
                    threading.Thread(target=relay, args=(channel, server.destinations[channel.chanid]), daemon=True).start()
        except (EOFError, OSError, paramiko.SSHException):
            pass
        finally:
            transport.close()
    while True:
        try:
            conn, _ = sock.accept()
        except OSError:
            return
        threading.Thread(target=serve, args=(conn,), daemon=True).start()

def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--driver", required=True)
    parser.add_argument("--only", help="Run one named scenario for local debugging; CI always runs the full suite")
    args = parser.parse_args()
    driver = str(pathlib.Path(args.driver).resolve())
    with tempfile.TemporaryDirectory(prefix="porter-fixture-") as folder:
        root = pathlib.Path(folder)
        key = paramiko.RSAKey.generate(2048)
        identity = paramiko.RSAKey.generate(2048)
        identity.write_private_key_file(str(root / "identity"))
        if os.name == "nt":
            subprocess.run(["powershell.exe", "-NoProfile", "-ExecutionPolicy", "Bypass", "-File", str(pathlib.Path(__file__).with_name("private-key-acl.ps1")), str(root / "identity")], check=True)
        modes = ("password", "custom", "settings", "key", "agent", "wrong", "cancel", "changed", "forwards", "bind", "unavailable", "reconnect", "jump-password", "jump-key", "forced", "persistence")
        if args.only and args.only not in modes:
            raise ValueError("Unknown scenario")
        for mode in ((args.only,) if args.only else modes):
            with listener() as ssh_sock, listener() as echo_sock:
                transports = []
                ssh_port = ssh_sock.getsockname()[1]
                remote_port = echo_sock.getsockname()[1]
                local_port = free_port()
                threading.Thread(target=echo, args=(echo_sock,), daemon=True).start()
                threading.Thread(target=ssh_server, args=(ssh_sock,key,identity,mode,transports), daemon=True).start()
                known_hosts = root / f"known-{mode}"
                if mode == "changed":
                    other = paramiko.RSAKey.generate(2048)
                    known_hosts.write_text(f"[127.0.0.1]:{ssh_port} {other.get_name()} {other.get_base64()}\n")
                config = root / "config"
                agent = Agent(identity) if mode == "agent" else None
                agent_option = '"' + agent.name.replace('\\', '\\\\') + '"' if agent else 'none'
                config.write_text(f'''Host fixture 127.0.0.1
    HostName 127.0.0.1
    User fixture
    Port {ssh_port}
    UserKnownHostsFile "{known_hosts.as_posix()}"
    GlobalKnownHostsFile NUL
    IdentityAgent {agent_option}
    IdentitiesOnly {'no' if agent else 'yes'}
    IdentityFile "{'none' if agent else (root / 'identity').as_posix()}"
    LogLevel VERBOSE
'''+("    LocalForward 127.0.0.1:1234 127.0.0.1:5678\n" if mode=="forwards" else ""))
                if mode == "settings":
                    with config.open("a") as out:
                        out.write("    ForkAfterAuthentication yes\n    ControlMaster auto\n    ControlPath ignored-fixture-socket\n    ControlPersist yes\n    FingerprintHash md5\n")
                occupied = None
                jump = None
                if mode in ("jump-password", "jump-key"):
                    jump = listener()
                    threading.Thread(target=ssh_server, args=(jump,key,identity,"key" if mode=="jump-key" else "password",transports), daemon=True).start()
                    with config.open("a") as out:
                        out.write(f'''    ProxyJump jump
Host jump
    HostName 127.0.0.1
    User fixture
    Port {jump.getsockname()[1]}
    UserKnownHostsFile "{known_hosts.as_posix()}"
    GlobalKnownHostsFile NUL
    IdentityAgent none
    IdentityFile "{(root/'identity').as_posix() if mode=='jump-key' else 'none'}"
    PreferredAuthentications {'publickey' if mode=='jump-key' else 'password'}
    KbdInteractiveAuthentication no
    NumberOfPasswordPrompts 1
    StrictHostKeyChecking ask
''')
                if mode == "bind":
                    occupied = listener()
                    local_port = occupied.getsockname()[1]
                try:
                    command = [driver,str(config),"fixture",str(local_port),str(free_port() if mode=="unavailable" else remote_port),mode]
                    if mode == "persistence":
                        # Each phase is a fresh application process against the same temporary state.
                        state = config.with_suffix(".porter.json")
                        for phase in ("persist-save", "persist-load", "persist-forget", "persist-after-forget", "persist-forget", "persist-wrong"):
                            subprocess.run(command[:-1] + [phase], check=True, timeout=50)
                            text = state.read_text()
                            assert PASSWORD not in text and "incorrect" not in text, "Plaintext password leaked into state"
                            passwords = json.loads(text).get("saved_passwords", [])
                            if phase in ("persist-forget", "persist-wrong"):
                                assert not passwords, "Forgotten or rejected password survived"
                            else:
                                assert passwords and passwords[0]["windows_dpapi"], "Protected password missing"
                    elif mode == "forced":
                        with subprocess.Popen(command, stdout=subprocess.PIPE, text=True) as process:
                            timeout = threading.Timer(40, process.kill)
                            timeout.start()
                            try:
                                assert process.stdout.readline().strip() == "READY", "Fixture did not reach Listening"
                                process.kill()
                                process.wait(timeout=5)
                            finally:
                                timeout.cancel()
                        deadline = time.monotonic() + 5
                        while True:
                            try:
                                with socket.create_connection(("127.0.0.1", local_port), .2):
                                    pass
                            except OSError:
                                break
                            assert time.monotonic() < deadline, "SSH survived forced Porter termination"
                            time.sleep(.05)
                        print("PASS forced: Windows job closed and SSH listener disappeared", flush=True)
                    else:
                        subprocess.run(command,check=True,timeout=50)
                    if agent:
                        assert agent.signatures > 0, "OpenSSH did not use the disposable agent"
                finally:
                    if occupied:
                        occupied.close()
                    if jump:
                        jump.close()
                    for transport in transports:
                        transport.close()
    print("All disposable SSH integration scenarios passed.")

if __name__ == "__main__":
    logging.getLogger("paramiko").addHandler(logging.NullHandler())
    main()
