"""Mastodon と Akkoma の API を、compose の Caddy を通して呼ぶ"""

import http.client
import json
import pathlib
import socket
import ssl
import subprocess
import time
import urllib.parse

STATE = pathlib.Path(__file__).with_name(".state.json")
CONTEXT = ssl._create_unverified_context()


class Connection(http.client.HTTPSConnection):
    def connect(self):
        sock = socket.create_connection(("127.0.0.1", 8443), timeout=30)
        self.sock = CONTEXT.wrap_socket(sock, server_hostname=self.host)


def request(method, url, body=None, headers=None):
    parts = urllib.parse.urlsplit(url)
    connection = Connection(parts.hostname)
    path = parts.path + (f"?{parts.query}" if parts.query else "")
    connection.request(method, path, body, headers or {})
    response = connection.getresponse()
    return response.status, dict(response.getheaders()), response.read()


def exec_in(service, *command):
    name = f"carabiner-interop_{service}_1"
    done = subprocess.run(["podman", "exec", name, *command], capture_output=True, text=True)
    if done.returncode != 0:
        raise RuntimeError(f"{command} failed: {done.stdout}{done.stderr}")
    return done.stdout.strip()


def tokens():
    if STATE.exists():
        return json.loads(STATE.read_text())
    exec_in(
        "mastodon-web", "bin/tootctl", "accounts", "create", "masto",
        "--email=masto@mastodon.example.com", "--confirmed", "--approve",
    )
    mastodon = exec_in(
        "mastodon-web", "bin/rails", "runner",
        "u = Account.find_local('masto').user;"
        "a = Doorkeeper::Application.create!(name: 'interop', redirect_uri: 'urn:ietf:wg:oauth:2.0:oob', scopes: 'read write follow');"
        "puts Doorkeeper::AccessToken.create!(application: a, resource_owner_id: u.id, scopes: 'read write follow').token",
    ).splitlines()[-1]
    exec_in(
        "akkoma", "/opt/akkoma/bin/pleroma_ctl", "user", "new", "akko", "akko@akkoma.example.com",
        "--password", "interop-password", "--assume-yes",
    )
    app = call("akkoma.example.com", None, "POST", "/v1/apps", client_name="interop", redirect_uris="urn:ietf:wg:oauth:2.0:oob", scopes="read write follow")
    form = urllib.parse.urlencode({
        "grant_type": "password", "username": "akko", "password": "interop-password", "scope": "read write follow",
        "client_id": app["client_id"], "client_secret": app["client_secret"],
    })
    status, _, body = request("POST", "https://akkoma.example.com/oauth/token", form, {"Content-Type": "application/x-www-form-urlencoded"})
    if status != 200:
        raise RuntimeError(f"cannot log in to Akkoma: {status} {body}")
    state = {"mastodon": mastodon, "akkoma": json.loads(body)["access_token"]}
    STATE.write_text(json.dumps(state))
    return state


def call(host, token, method, path, **params):
    headers = {"Content-Type": "application/json"}
    if token:
        headers["Authorization"] = f"Bearer {token}"
    status, _, body = request(method, f"https://{host}/api{path}", json.dumps(params) if method != "GET" else None, headers)
    if status >= 300:
        raise RuntimeError(f"{host} {method} {path}: {status} {body[:300]}")
    return json.loads(body)


def mastodon(method, path, **params):
    return call("mastodon.example.com", tokens()["mastodon"], method, path, **params)


def akkoma(method, path, **params):
    return call("akkoma.example.com", tokens()["akkoma"], method, path, **params)


def wait_for(what, probe, seconds=60):
    """`probe` が真の値を返すまで待ち、その値を返す"""
    deadline = time.monotonic() + seconds
    while time.monotonic() < deadline:
        value = probe()
        if value:
            print(f"ok   {what}")
            return value
        time.sleep(1)
    raise SystemExit(f"FAIL {what}: not observed within {seconds} s")
