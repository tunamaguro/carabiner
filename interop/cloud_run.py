"""インスタンス数が 0 になる Cloud Run と、Cloud Tasks とメタデータサーバーのまねをする

carabiner は、要求がない間は一時停止し、しばらく要求がなければ終了する。次の要求が届くと起動する。
"""

import http.client
import http.server
import json
import os
import signal
import socket
import subprocess
import threading
import time
import urllib.parse

PUBLIC_PORT = 3000
APP_PORT = 3001
TASKS_PORT = 8900
IDLE_SECONDS = 3


class Instance:
    """一つだけのコンテナのインスタンス"""

    def __init__(self):
        self.lock = threading.Lock()
        self.process = None
        self.active = 0
        self.idle_since = time.monotonic()
        threading.Thread(target=self.stop_when_idle, daemon=True).start()

    def enter(self):
        with self.lock:
            self.active += 1
            if self.process is None or self.process.poll() is not None:
                started = time.monotonic()
                env = {**os.environ, "CARABINER_LISTEN": f"127.0.0.1:{APP_PORT}"}
                self.process = subprocess.Popen(["/app/carabiner", "serve"], env=env)
                while self.process.poll() is None:
                    try:
                        socket.create_connection(("127.0.0.1", APP_PORT), 1).close()
                        break
                    except OSError:
                        time.sleep(0.002)
                print(f"started in {time.monotonic() - started:.3f} s", flush=True)
            elif self.active == 1:
                self.process.send_signal(signal.SIGCONT)

    def leave(self):
        with self.lock:
            self.active -= 1
            if self.active == 0:
                self.idle_since = time.monotonic()
                self.process.send_signal(signal.SIGSTOP)

    def stop_when_idle(self):
        while True:
            time.sleep(0.2)
            with self.lock:
                is_running = self.process is not None and self.process.poll() is None
                if is_running and self.active == 0 and time.monotonic() - self.idle_since > IDLE_SECONDS:
                    self.process.send_signal(signal.SIGTERM)
                    self.process.send_signal(signal.SIGCONT)
                    print("stopped", self.process.wait(10), flush=True)


class Front(http.server.BaseHTTPRequestHandler):
    """要求が届いたらインスタンスを起こし、そのまま渡す"""

    protocol_version = "HTTP/1.1"
    instance = Instance()

    def forward(self):
        body = self.rfile.read(int(self.headers.get("Content-Length", 0)))
        self.instance.enter()
        try:
            connection = http.client.HTTPConnection("127.0.0.1", APP_PORT, timeout=300)
            connection.putrequest(self.command, self.path, skip_host=True, skip_accept_encoding=True)
            for name, value in self.headers.items():
                if name.lower() not in ("connection", "transfer-encoding", "content-length"):
                    connection.putheader(name, value)
            connection.putheader("Content-Length", str(len(body)))
            connection.putheader("Connection", "close")
            connection.endheaders(body)
            response = connection.getresponse()
            content = response.read()
        finally:
            self.instance.leave()
        self.send_response(response.status)
        for name, value in response.getheaders():
            if name.lower() not in ("connection", "transfer-encoding", "content-length"):
                self.send_header(name, value)
        self.send_header("Content-Length", str(len(content)))
        self.end_headers()
        if self.command != "HEAD":
            self.wfile.write(content)

    do_GET = do_POST = do_HEAD = forward

    def log_message(self, *_):
        pass


class Google(http.server.BaseHTTPRequestHandler):
    """メタデータサーバーと Cloud Tasks の API"""

    names = set()

    def do_GET(self):
        assert self.headers["Metadata-Flavor"] == "Google"
        self.answer(200, {"access_token": "interop", "expires_in": 3600, "token_type": "Bearer"})

    def do_POST(self):
        assert self.headers["Authorization"] == "Bearer interop"
        task = json.loads(self.rfile.read(int(self.headers["Content-Length"])))["task"]
        assert self.path == "/v2/" + task["name"].split("/tasks/")[0] + "/tasks", self.path
        if task["name"] in self.names:
            return self.answer(409, {"error": {"status": "ALREADY_EXISTS"}})
        self.names.add(task["name"])
        threading.Thread(target=dispatch, args=(task,), daemon=True).start()
        self.answer(200, task)

    def answer(self, status, document):
        content = json.dumps(document).encode()
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(content)))
        self.end_headers()
        self.wfile.write(content)

    def log_message(self, *_):
        pass


def dispatch(task):
    at = time.mktime(time.strptime(task["scheduleTime"], "%Y-%m-%dT%H:%M:%SZ")) - time.timezone
    time.sleep(max(0, at - time.time()))
    request = task["httpRequest"]
    for attempt in range(5):
        path = urllib.parse.urlsplit(request["url"]).path
        connection = http.client.HTTPConnection("127.0.0.1", PUBLIC_PORT, timeout=600)
        connection.request(request["httpMethod"], path, b"", request["headers"])
        status = connection.getresponse().status
        print(task["name"].split("/")[-1], status, flush=True)
        if 200 <= status < 300:
            return
        time.sleep(2**attempt)


if __name__ == "__main__":
    google = http.server.ThreadingHTTPServer(("127.0.0.1", TASKS_PORT), Google)
    threading.Thread(target=google.serve_forever, daemon=True).start()
    http.server.ThreadingHTTPServer(("0.0.0.0", PUBLIC_PORT), Front).serve_forever()
