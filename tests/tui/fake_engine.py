"""A stand-in for the engine's API on a unix socket, with fixed answers, for
the terminal UI's tests: no daemon, no containers, nothing real is touched.

    python3 fake_engine.py /tmp/x/run/docker.sock     # then KIRI_SOCKET=... piri tui
"""

import json
import os
import socket
import struct
import sys
import threading
import time

CONTAINERS = [
    {
        "Id": "a1" * 32, "Names": ["/web"], "Image": "nginx:alpine", "State": "running",
        "Status": "Up 3 hours", "Command": "nginx -g 'daemon off;'",
        "Ports": [{"PrivatePort": 80, "PublicPort": 8080, "Type": "tcp", "IP": "0.0.0.0"}],
        "Labels": {"com.docker.compose.project": "shop", "com.docker.compose.service": "web"},
    },
    {
        "Id": "b2" * 32, "Names": ["/db"], "Image": "postgres:17", "State": "running",
        "Status": "Up 3 hours (healthy)", "Command": "postgres", "Ports": [{"PrivatePort": 5432, "Type": "tcp"}],
        "Labels": {"com.docker.compose.project": "shop", "com.docker.compose.service": "db"},
    },
    {
        "Id": "c3" * 32, "Names": ["/nightly-job"], "Image": "alpine:3", "State": "exited",
        "Status": "Exited (0) 2 days ago", "Command": "backup.sh", "Ports": [], "Labels": {},
    },
]

INFO = {
    "KiriVmAwake": True, "ContainersRunning": 2, "NCPU": 4, "KiriMemoryUsed": 1288490188,
    "KiriMemoryCeiling": 8589934592, "KiriMemoryTarget": 8589934592, "MemTotal": 8589934592,
    "KernelVersion": "6.18.0", "OperatingSystem": "Piri",
}

LOG = [(1, "hello from web\n"), (2, "\x1b[33mwarning\x1b[0m: \x1b]0;title\x07slow request\n")]


def inspect(c):
    return {
        "Id": c["Id"], "Name": c["Names"][0], "Created": "2026-12-26T08:00:00Z",
        "State": {"Status": c["State"], "ExitCode": 0, "Error": ""},
        "Config": {"Env": ["APP_ENV=production", "API_TOKEN=do-not-show"], "Tty": False},
        "HostConfig": {"RestartPolicy": {"Name": "unless-stopped"}},
        "NetworkSettings": {"Ports": {"80/tcp": [{"HostIp": "0.0.0.0", "HostPort": "8080"}]}, "Networks": {}},
        "Mounts": [],
    }


class Engine:
    """`version`: what /version says; Docker's own has no KiriVersion."""

    def __init__(self, path, version=None):
        self.path = path
        self.version = version or {"Version": "29.0.0", "KiriVersion": "0.6.5-test", "ApiVersion": "1.52"}
        self.requests = []
        os.makedirs(os.path.dirname(path), exist_ok=True)
        self.server = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        self.server.bind(path)
        self.server.listen(64)
        self.closed = False
        threading.Thread(target=self._accept, daemon=True).start()

    def close(self):
        self.closed = True
        self.server.close()

    def _accept(self):
        while not self.closed:
            try:
                conn, _ = self.server.accept()
            except OSError:
                return
            threading.Thread(target=self._serve, args=(conn,), daemon=True).start()

    def _serve(self, conn):
        try:
            data = b""
            while b"\r\n\r\n" not in data:
                part = conn.recv(4096)
                if not part:
                    return
                data += part
            head, _, body = data.partition(b"\r\n\r\n")
            lines = head.decode("latin-1").split("\r\n")
            method, target, _ = lines[0].split(" ", 2)
            headers = dict(line.split(": ", 1) for line in lines[1:] if ": " in line)
            want = int(headers.get("Content-Length", 0))
            while len(body) < want:
                body += conn.recv(4096)
            self.requests.append((method, target))
            self._route(conn, method, target)
        except (BrokenPipeError, ConnectionResetError, OSError):
            pass
        finally:
            try:
                conn.close()
            except OSError:
                pass

    @staticmethod
    def _reply(conn, value, status=200):
        body = value if isinstance(value, bytes) else json.dumps(value).encode()
        conn.sendall(
            f"HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {len(body)}\r\n"
            f"Connection: close\r\n\r\n".encode() + body
        )

    @staticmethod
    def _chunked(conn, chunks):
        conn.sendall(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n")
        for c in chunks:
            conn.sendall(f"{len(c):x}\r\n".encode() + c + b"\r\n")

    def _hold(self, conn):
        """Keeps a stream open until the other end goes."""
        conn.settimeout(0.5)
        while not self.closed:
            try:
                if not conn.recv(1024):
                    return
            except socket.timeout:
                continue

    def _route(self, conn, method, target):
        path, _, query = target.partition("?")
        if path.startswith("/v1."):
            path = "/" + path.split("/", 2)[2]
        parts = path.strip("/").split("/")
        if path == "/_ping":
            return self._reply(conn, b"OK")
        if path == "/info":
            return self._reply(conn, INFO)
        if path == "/version":
            return self._reply(conn, self.version)
        if path == "/containers/json":
            return self._reply(conn, CONTAINERS)
        if path == "/images/json":
            return self._reply(conn, [{"Id": "sha256:1", "RepoTags": ["nginx:alpine"]}])
        if path == "/volumes":
            return self._reply(conn, {"Volumes": [{"Name": "data"}]})
        if path == "/networks":
            return self._reply(conn, [{"Id": "n1", "Name": "bridge"}])
        if path in ("/events", "/kiri/plugins/events"):
            self._chunked(conn, [])
            return self._hold(conn)
        if len(parts) == 3 and parts[0] == "containers":
            found = [c for c in CONTAINERS if c["Id"] == parts[1]]
            if not found:
                return self._reply(conn, {"message": "no such container"}, 404)
            what = parts[2]
            if what == "json":
                return self._reply(conn, inspect(found[0]))
            if what == "logs":
                self._chunked(conn, [bytes([s, 0, 0, 0]) + struct.pack(">I", len(t)) + t.encode() for s, t in LOG])
                return self._hold(conn)
            if what == "stats":
                # The same counters each time: a steady 0% and 64 MB.
                sample = {
                    "cpu_stats": {"cpu_usage": {"total_usage": 1000}, "system_cpu_usage": int(time.monotonic() * 1e9), "online_cpus": 4},
                    "memory_stats": {"usage": 64 << 20, "limit": 8 << 30, "stats": {"inactive_file": 0}},
                }
                return self._reply(conn, sample)
            if what == "exec" and method == "POST":
                return self._reply(conn, {"Id": "e1"}, 201)
        if parts[:1] == ["exec"] and len(parts) == 3:
            if parts[2] == "resize":
                return self._reply(conn, {})
            if parts[2] == "start" and method == "POST":
                conn.sendall(b"HTTP/1.1 101 UPGRADED\r\nConnection: Upgrade\r\nUpgrade: tcp\r\n\r\nFAKE-SHELL$ ")
                conn.settimeout(20)
                typed = b""
                while b"\r" not in typed:
                    part = conn.recv(1024)
                    if not part:
                        return
                    typed += part
                    conn.sendall(part)
                conn.sendall(b"\r\nbye\r\n")
                return None
        return self._reply(conn, {"message": "not in the fake engine"}, 404)


if __name__ == "__main__":
    engine = Engine(sys.argv[1])
    print(f"fake engine on {sys.argv[1]}", flush=True)
    try:
        while True:
            time.sleep(3600)
    except KeyboardInterrupt:
        engine.close()
