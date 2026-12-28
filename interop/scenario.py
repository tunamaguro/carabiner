"""carabiner の Web UI と相手の API を操作して、連合の機能を端から端まで確かめる"""

import base64
import html
import re
import struct
import time
import urllib.parse
import uuid
import zlib

from peers import akkoma, exec_in, mastodon, request, tokens, wait_for

ORIGIN = "https://carabiner.example.com"
TAG = str(int(time.time()))


class Browser:
    """ログインした利用者のブラウザ"""

    def __init__(self):
        self.cookie = ""

    def send(self, method, path, body=None, content_type=None):
        headers = {"Cookie": self.cookie, "Origin": ORIGIN, "Accept": "text/html"}
        if content_type:
            headers["Content-Type"] = content_type
        url = urllib.parse.urljoin(ORIGIN, path)
        status, headers, page = request(method, url, body, headers)
        if "set-cookie" in {name.lower() for name in headers}:
            cookie = next(value for name, value in headers.items() if name.lower() == "set-cookie")
            self.cookie = cookie.split(";")[0]
        if status in (302, 303, 307):
            location = next(value for name, value in headers.items() if name.lower() == "location")
            return self.send("GET", location)
        if status >= 400:
            message = re.sub(r"<[^>]+>|\s+", " ", page.decode())
            raise RuntimeError(f"{method} {path}: {status} {message[-300:]}")
        return page.decode()

    def open(self, path):
        return self.send("GET", path)

    def submit(self, path, **form):
        return self.send("POST", path, urllib.parse.urlencode(form), "application/x-www-form-urlencoded")

    def submit_files(self, path, form):
        boundary = uuid.uuid4().hex
        body = b""
        for name, value in form.items():
            is_file = isinstance(value, bytes)
            filename = '; filename="image.png"\r\nContent-Type: image/png' if is_file else ""
            head = f'--{boundary}\r\nContent-Disposition: form-data; name="{name}"{filename}\r\n\r\n'
            body += head.encode() + (value if is_file else str(value).encode()) + b"\r\n"
        body += f"--{boundary}--\r\n".encode()
        return self.send("POST", path, body, f"multipart/form-data; boundary={boundary}")

    def publish(self, text, visibility="public", **fields):
        self.submit_files("/compose", {"text": text, "visibility": visibility, **fields})

    def posts(self, path="/"):
        """ページにある投稿の ID と HTML"""
        return re.findall(r'<article class="post" id="p(\d+)">(.*?)</article>', self.open(path), re.S)

    def find(self, text, path="/"):
        return next(((id, post) for id, post in self.posts(path) if text in plain(post)), None)

    def act(self, post, action, **form):
        self.submit(f"/actions/posts/{post}/{action}", **form)

    def account(self, handle):
        page = self.open("/search?" + urllib.parse.urlencode({"q": handle}))
        found = re.search(r"/actions/accounts/(\d+)/", page)
        return found and found[1]


def plain(markup):
    return re.sub(r"\s+", " ", html.unescape(re.sub(r"<[^>]+>", "", markup)))


def png(color):
    """一色で塗った PNG"""
    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))

    size = 64
    rows = (b"\0" + bytes(color) * size) * size
    header = struct.pack(">IIBBBBB", size, size, 8, 2, 0, 0, 0)
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", header) + chunk(b"IDAT", zlib.compress(rows)) + chunk(b"IEND", b"")


def mp4():
    """一色の短い動画"""
    made = exec_in(
        "mastodon-web", "bash", "-c",
        "head -c $((64 * 64 * 3 * 25)) /dev/zero"
        " | ffmpeg -v error -f rawvideo -pixel_format rgb24 -video_size 64x64 -framerate 25 -i - -pix_fmt yuv420p -y /tmp/black.mp4"
        " && base64 -w0 /tmp/black.mp4",
    )
    return base64.b64decode(made)


def upload(host, token, description, file, kind):
    boundary = uuid.uuid4().hex
    body = (
        f'--{boundary}\r\nContent-Disposition: form-data; name="description"\r\n\r\n{description}\r\n'
        f'--{boundary}\r\nContent-Disposition: form-data; name="file"; filename="a.{kind.split("/")[1]}"\r\nContent-Type: {kind}\r\n\r\n'
    ).encode() + file + f"\r\n--{boundary}--\r\n".encode()
    headers = {"Authorization": f"Bearer {token}", "Content-Type": f"multipart/form-data; boundary={boundary}"}
    status, _, answer = request("POST", f"https://{host}/api/v1/media", body, headers)
    assert status == 200, (status, answer[:300])
    return re.search(rb'"id":\s*"([^"]+)"', answer)[1].decode()


def password_of(username):
    try:
        shown = exec_in("carabiner", "/app/carabiner", "admin", "create", username)
    except RuntimeError:
        shown = exec_in("carabiner", "/app/carabiner", "admin", "reset-password", username)
    return re.search(r"password: (\S+)", shown)[1]


def check(what, condition, detail=""):
    if not condition:
        raise SystemExit(f"FAIL {what} {detail}")
    print(f"ok   {what}")


def check_peer(alice, name, api, host, user):
    print("==", name)
    me = f"@{user}@{host}"
    my_id = api("GET", "/v1/accounts/verify_credentials")["id"]
    others = lambda path: [account["acct"] for account in api("GET", path)]
    home = lambda text: next((s for s in api("GET", "/v1/timelines/home") if text in plain(s["content"])), None)

    # フォロー
    found = wait_for(f"{name} finds alice", lambda: api("GET", "/v2/search?q=@alice@carabiner.example.com&resolve=true&type=accounts")["accounts"])
    alice_id = found[0]["id"]
    api("POST", f"/v1/accounts/{alice_id}/follow")
    relationship = lambda: api("GET", f"/v1/accounts/relationships?id[]={alice_id}")[0]
    wait_for(f"alice accepts the follow of {name}", lambda: relationship()["following"])
    wait_for("alice is notified of the follower", lambda: re.search(rf"にフォローされました.*?@{user}@{re.escape(host)}", alice.open("/notifications"), re.S))
    peer_id = alice.account(me)
    alice.submit(f"/actions/accounts/{peer_id}/follow")
    is_followed = lambda: any("alice" in acct for acct in others(f"/v1/accounts/{my_id}/followers"))
    wait_for(f"alice follows {me}", is_followed)

    # 公開範囲、返信、スレッド
    for visibility, expected in (("public", "public"), ("unlisted", "unlisted"), ("followers", "private")):
        text = f"{visibility} for {name} {TAG}"
        alice.publish(f"{text} https://example.com/?a=1&b=2", visibility)
        status = wait_for(f"{name} receives the {visibility} post", lambda: home(text))
        check(f"its visibility is {expected}", status["visibility"] == expected, status["visibility"])
    api("POST", "/v1/statuses", status=f"@alice@carabiner.example.com reply from {name} {TAG}", in_reply_to_id=status["id"], visibility="private")
    reply, _ = wait_for(f"alice receives the reply of {name}", lambda: alice.find(f"reply from {name} {TAG}"))
    check("alice is notified of the reply", alice.find(f"reply from {name} {TAG}", "/notifications"))
    alice.publish(f"answer to {name} {TAG}", "followers", reply_to=reply)
    wait_for(f"{name} threads the answer", lambda: [s for s in api("GET", f"/v1/statuses/{status['id']}/context")["descendants"] if f"answer to {name} {TAG}" in plain(s["content"])])
    thread = plain(alice.open(f"/{me}/{reply}"))
    order = [thread.find(text) for text in (f"followers for {name} {TAG}", f"reply from {name} {TAG}", f"answer to {name} {TAG}")]
    check("the thread shows the three posts in order", -1 < order[0] < order[1] < order[2], order)

    # ダイレクトな投稿
    alice.publish(f"{me} secret for {name} {TAG}", "direct")
    mentions = lambda text: next((n["status"] for n in api("GET", "/v1/notifications") if n["type"] == "mention" and text in plain(n["status"]["content"])), None)
    status = wait_for(f"{name} receives the direct post", lambda: mentions(f"secret for {name} {TAG}"))
    check("its visibility is direct", status["visibility"] == "direct", status["visibility"])
    api("POST", "/v1/statuses", status=f"@alice@carabiner.example.com secret from {name} {TAG}", in_reply_to_id=status["id"], visibility="direct")
    _, markup = wait_for(f"alice receives the direct reply of {name}", lambda: alice.find(f"secret from {name} {TAG}", "/notifications"))
    check("it is marked as direct", 'title="宛先だけ"' in markup, markup)

    # 注意書きと編集
    secret = api("POST", "/v1/statuses", status=f"first draft from {name} {TAG}", spoiler_text=f"warning of {name}", visibility="public")
    _, markup = wait_for(f"alice receives the post of {name} with a warning", lambda: alice.find(f"first draft from {name} {TAG}"))
    check("it is folded behind the warning", f'<summary dir="auto">warning of {name}</summary>' in markup, markup)
    # Mastodon は、投稿と同じ秒の編集を、編集として知らせない
    time.sleep(2)
    api("PUT", f"/v1/statuses/{secret['id']}", status=f"second draft from {name} {TAG}", spoiler_text="")
    wait_for(f"alice sees the edit of {name}", lambda: alice.find(f"second draft from {name} {TAG}"))
    check("the first draft and the warning are gone", not alice.find(f"first draft from {name} {TAG}") and "<summary dir" not in alice.find(f"second draft from {name} {TAG}")[1])

    # こちらからのいいねとブースト
    theirs = api("POST", "/v1/statuses", status=f"plain post from {name} {TAG}", visibility="public")
    post, _ = wait_for(f"alice receives the post of {name}", lambda: alice.find(f"plain post from {name} {TAG}"))
    # Akkoma は、同じ投稿への操作が同時に届くと、一方を失う。相手に届いてから次の操作をする。
    has_alice = lambda kind: any("alice" in acct for acct in others(f"/v1/statuses/{theirs['id']}/{kind}"))
    alice.act(post, "react")
    wait_for(f"{name} receives the like", lambda: has_alice("favourited_by"))
    alice.act(post, "boost")
    wait_for(f"{name} receives the boost", lambda: has_alice("reblogged_by"))
    alice.act(post, "unreact")
    wait_for(f"{name} receives the cancelled like", lambda: not has_alice("favourited_by"))
    alice.act(post, "unboost")
    wait_for(f"{name} receives the cancelled boost", lambda: not has_alice("reblogged_by"))

    # 相手からのいいねとブースト
    text = f"public for {name} {TAG}"
    ours = home(text)["id"]
    notices = lambda word: re.search(rf"{word}.*?@{user}@{re.escape(host)}.*?{re.escape(text)}", plain(alice.open("/notifications")))
    api("POST", f"/v1/statuses/{ours}/favourite")
    wait_for("alice is notified of the like", lambda: notices("がいいねしました"))
    api("POST", f"/v1/statuses/{ours}/reblog")
    wait_for("alice is notified of the boost", lambda: notices("がブーストしました"))
    api("POST", f"/v1/statuses/{ours}/unfavourite")
    api("POST", f"/v1/statuses/{ours}/unreblog")
    wait_for("both notifications disappear when cancelled", lambda: not notices("がいいねしました") and not notices("がブーストしました"))
    if name == "Akkoma":
        api("PUT", f"/v1/pleroma/statuses/{ours}/reactions/{urllib.parse.quote('🎉')}")
        wait_for("alice is notified of the emoji reaction", lambda: notices("が 🎉 でリアクションしました"))

    # 画像
    alice.publish(f"image for {name} {TAG}", **{"image-0": png((200, 0, 0)), "description-0": "a red square"})
    status = wait_for(f"{name} receives the image", lambda: (s := home(f"image for {name} {TAG}")) and s["media_attachments"] and s)
    check("its description is kept", status["media_attachments"][0]["description"] == "a red square")
    media = upload(host, tokens()[name.lower()], "a blue square", png((0, 90, 200)), "image/png")
    api("POST", "/v1/statuses", status=f"image from {name} {TAG}", media_ids=[media], visibility="public")
    _, markup = wait_for(f"alice receives the image of {name}", lambda: alice.find(f"image from {name} {TAG}"))
    check("it is loaded from the other server", re.search(rf'<img src="https://{re.escape(host)}/[^"]+" alt="a blue square"', markup), markup)
    api("POST", "/v1/statuses", status=f"poll from {name} {TAG}", poll={"options": ["a", "b"], "expires_in": 3600}, visibility="public")
    _, markup = wait_for(f"alice receives the poll of {name}", lambda: alice.find(f"poll from {name} {TAG}"))
    check("it links to the original", "元の投稿を開く" in markup)

    # 動画
    alice.publish(f"video for {name} {TAG}", **{"image-0": mp4(), "description-0": "a black video"})
    status = wait_for(f"{name} receives the video", lambda: (s := home(f"video for {name} {TAG}")) and s["media_attachments"] and s)
    # Mastodon は、音のない動画を gifv と呼ぶ
    check("it is a video", status["media_attachments"][0]["type"] in ("video", "gifv"), status["media_attachments"])
    media = upload(host, tokens()[name.lower()], "a video", mp4(), "video/mp4")
    api("POST", "/v1/statuses", status=f"video from {name} {TAG}", media_ids=[media], visibility="public")
    _, markup = wait_for(f"alice receives the video of {name}", lambda: alice.find(f"video from {name} {TAG}"))
    check("it links to the video", "動画を開く" in markup, markup)

    # 削除
    doomed = home(f"image for {name} {TAG}")["id"]
    alice.act(alice.find(f"image for {name} {TAG}")[0], "delete")
    wait_for(f"{name} deletes the post that alice deleted", lambda: not exists(api, f"/v1/statuses/{doomed}"))
    api("DELETE", f"/v1/statuses/{theirs['id']}")
    wait_for(f"alice no longer sees the post that {name} deleted", lambda: not alice.find(f"plain post from {name} {TAG}"))

    # プロフィール
    alice.submit_files("/settings/profile", {"display_name": f"Alice {TAG}", "bio": f"bio for {name}", "avatar": png((0, 160, 80))})
    wait_for(f"{name} sees the new profile", lambda: (a := api("GET", f"/v1/accounts/{alice_id}")) and a["display_name"] == f"Alice {TAG}" and f"bio for {name}" in a["note"])
    api("PATCH", "/v1/accounts/update_credentials", display_name=f"{name} {TAG}")
    wait_for(f"alice sees the new name of {name}", lambda: f"{name} {TAG}" in plain(alice.open(f"/{me}")))

    # 承認制
    alice.submit(f"/actions/accounts/{peer_id}/unfollow")
    wait_for(f"{name} sees the unfollow", lambda: not is_followed())
    api("PATCH", "/v1/accounts/update_credentials", locked=True)
    time.sleep(2)
    alice.submit(f"/actions/accounts/{peer_id}/follow")
    asked = wait_for(f"{name} shows the request of alice", lambda: [a for a in api("GET", "/v1/follow_requests") if "alice" in a["acct"]])
    check("the follow is pending", "承認待ち" in alice.open(f"/{me}"))
    api("POST", f"/v1/follow_requests/{asked[0]['id']}/authorize")
    wait_for("the follow is accepted", lambda: "フォロー中" in alice.open(f"/{me}"))
    api("PATCH", "/v1/accounts/update_credentials", locked=False)

    # ミュートとブロック
    api("POST", "/v1/statuses", status=f"noise from {name} {TAG}", visibility="public")
    wait_for(f"alice sees the noise of {name}", lambda: alice.find(f"noise from {name} {TAG}"))
    alice.submit(f"/actions/accounts/{peer_id}/mute")
    check("a muted account is not shown", not alice.find(f"noise from {name} {TAG}"))
    alice.submit(f"/actions/accounts/{peer_id}/unmute")
    check("it is shown again", alice.find(f"noise from {name} {TAG}"))
    alice.submit(f"/actions/accounts/{peer_id}/block")
    wait_for("a block removes the follows", lambda: not is_followed() and not relationship()["following"])
    alice.submit(f"/actions/accounts/{peer_id}/unblock")


def exists(api, path):
    try:
        api("GET", path)
    except RuntimeError as error:
        if ": 404" in str(error) or ": 410" in str(error):
            return False
        raise
    return True


def check_moderation(alice, peers):
    """招待、凍結、アカウントの削除、連合の遮断"""
    print("== moderation")
    username = f"bob{TAG}"
    invite = re.search(r'value="https://carabiner.example.com(/invite/[0-9a-f]+)"', alice.submit("/invites"))[1]
    bob = Browser()
    bob.submit(invite, username=username, password="long-password")
    bob.publish(f"hello from bob {TAG}")
    bob_id = re.search(r"/actions/accounts/(\d+)/", alice.open(f"/@{username}"))[1]
    followers = {}
    for name, api, _ in peers:
        found = wait_for(f"{name} finds bob", lambda: api("GET", f"/v2/search?q=@{username}@carabiner.example.com&resolve=true&type=accounts")["accounts"])
        followers[name] = found[0]["id"]
        api("POST", f"/v1/accounts/{found[0]['id']}/follow")
        wait_for(f"{name} follows bob", lambda: api("GET", f"/v1/accounts/relationships?id[]={found[0]['id']}")[0]["following"])

    actor = lambda: request("GET", f"{ORIGIN}/users/{bob_id}", None, {"Accept": "application/activity+json"})[0]
    alice.submit(f"/admin/accounts/{bob_id}/suspend")
    check("a suspended account is not served", actor() == 404, actor())
    try:
        bob.open("/notifications")
        page = bob.open("/")
    except RuntimeError:
        page = ""
    check("a suspended account is logged out", "ログインする" in page or not page)
    alice.submit(f"/admin/accounts/{bob_id}/unsuspend")
    check("it is served again", actor() == 200, actor())

    bob.submit("/login", username=username, password="long-password")
    bob.submit("/settings/delete", password="long-password")
    check("a deleted account is gone", actor() == 410, actor())
    for name, api, _ in peers:
        path = f"/v1/accounts/{followers[name]}"
        is_gone = lambda: not exists(api, path) or api("GET", path).get("suspended") or not api("GET", f"/v1/accounts/relationships?id[]={followers[name]}")[0]["following"]
        wait_for(f"{name} deletes bob", is_gone)

    for name, api, host in peers:
        user = api("GET", "/v1/accounts/verify_credentials")["username"]
        peer_id = alice.account(f"@{user}@{host}")
        alice.submit(f"/actions/accounts/{peer_id}/follow")
        api("POST", "/v1/statuses", status=f"@alice@carabiner.example.com before the block {name} {TAG}", visibility="public")
        wait_for(f"alice receives a mention of {name}", lambda: alice.find(f"before the block {name} {TAG}", "/notifications"))
        alice.submit("/admin/hosts/block", host=host)
        check(f"nothing of the blocked {host} is shown", not alice.find(f"before the block {name} {TAG}", "/notifications"))
        api("POST", "/v1/statuses", status=f"@alice@carabiner.example.com after the block {name} {TAG}", visibility="public")
        time.sleep(4)
        alice.submit("/admin/hosts/unblock", host=host)
        check(f"nothing sent while {host} was blocked is kept", not alice.find(f"after the block {name} {TAG}", "/notifications"))


if __name__ == "__main__":
    alice = Browser()
    alice.submit("/login", username="alice", password=password_of("alice"))
    peers = [("Mastodon", mastodon, "mastodon.example.com"), ("Akkoma", akkoma, "akkoma.example.com")]
    for name, api, host in peers:
        check_peer(alice, name, api, host, {"Mastodon": "masto", "Akkoma": "akko"}[name])
    check_moderation(alice, peers)
    print("ALL OK")
