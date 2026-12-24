#!/usr/bin/env python3
"""A stand-in for Spotify's accounts and Web API, for running bloodstream end to end offline.

Usage: fake_spotify.py PORT [--no-device] [--playing] [--lag]
--playing starts with music on "Fake Speaker".
--lag reports a change of device two seconds late, as Spotify can.
POST /test/open adds the player "Test Mac", as opening the Spotify app would. With ?id=ID&name=NAME
it adds that one, to stand in for the built-in player, which cannot connect to this server.
Every request is logged to stderr.
"""
import base64, hashlib, json, sys, time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import parse_qs, urlsplit, urlencode

challenges = {}
devices = {} if "--no-device" in sys.argv else {"dev1": "Fake Speaker"}
state = {"on": "dev1", "playing": "--playing" in sys.argv, "uri": "spotify:track:t0",
         "active": "--playing" in sys.argv, "progress": 30000, "volume": 50, "shuffle": False, "repeat": "off", "expired_once": False}

def move_to(id):
    if id != state["on"]:
        state.update(was=state["on"], moved_at=time.time(), on=id)

def shown():
    late = "--lag" in sys.argv and time.time() - state.get("moved_at", 0) < 2
    return state["was"] if late else state["on"]

def track(i, name=None):
    return {"type": "track", "id": f"t{i}", "uri": f"spotify:track:t{i}", "name": name or f"Song {i:03d}",
            "duration_ms": 180000 + i * 1000, "artists": [{"name": "Fake Artist"}], "album": {"name": "Fake Album", "images": [
                {"url": f"http://127.0.0.1:{sys.argv[1]}/cover/{i}", "width": 300, "height": 300}]}}

def album(i):
    return {"type": "album", "id": f"al{i}", "uri": f"spotify:album:al{i}", "name": f"Album {i}",
            "release_date": "1999-01-01", "artists": [{"name": "Fake Artist"}]}

def artist(i):
    return {"type": "artist", "id": f"ar{i}", "uri": f"spotify:artist:ar{i}", "name": f"Artist {i}"}

def playlist(i):
    return {"type": "playlist", "id": f"pl{i}", "uri": f"spotify:playlist:pl{i}", "name": f"Mix {i}",
            "owner": {"display_name": "me"}, "items": {"total": 3}}

def paged(make, q, total):
    off, lim = int(q.get("offset", ["0"])[0]), int(q.get("limit", ["20"])[0])
    end = min(off + lim, total)
    return {"items": [make(i) for i in range(off, end)], "next": "more" if end < total else None, "total": total}

class H(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def reply(self, code, body=None):
        data = b"" if body is None else json.dumps(body).encode()
        self.send_response(code)
        if data:
            self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def body(self):
        return self.rfile.read(int(self.headers.get("Content-Length") or 0)).decode()

    def handle_any(self):
        url = urlsplit(self.path)
        q, p, body = parse_qs(url.query), url.path, self.body()
        print(f"{self.command} {self.path} {body}", file=sys.stderr, flush=True)
        # Spotify answers 411 to a write that does not declare its length.
        if self.command in ("PUT", "POST") and self.headers.get("Content-Length") is None:
            return self.reply(411, {"error": {"status": 411, "message": "Length Required"}})
        if p == "/test/open":
            devices[q.get("id", ["mac1"])[0]] = q.get("name", ["Test Mac"])[0]
            return self.reply(204)
        if p.startswith("/cover/"):
            # A gradient that differs by track, as a PPM picture.
            blue = int(p[7:]) * 60 % 256
            data = b"P6 300 300 255\n" + bytes(c for y in range(300) for x in range(300) for c in (x * 255 // 299, y * 255 // 299, blue))
            self.send_response(200)
            self.send_header("Content-Length", str(len(data)))
            self.end_headers()
            self.wfile.write(data)
            return
        if p == "/authorize":
            code = f"code{len(challenges)}"
            challenges[code] = q["code_challenge"][0]
            self.send_response(302)
            self.send_header("Location", q["redirect_uri"][0] + "?" + urlencode({"code": code, "state": q["state"][0]}))
            self.send_header("Content-Length", "0")
            self.end_headers()
            return
        if p == "/api/token":
            f = {k: v[0] for k, v in parse_qs(body).items()}
            if f["grant_type"] == "authorization_code":
                got = base64.urlsafe_b64encode(hashlib.sha256(f["code_verifier"].encode()).digest()).rstrip(b"=").decode()
                if challenges.get(f["code"]) != got:
                    return self.reply(400, {"error": "invalid_grant", "error_description": "bad verifier"})
                return self.reply(200, {"access_token": "access1", "refresh_token": "refresh1", "expires_in": 3600})
            if f.get("refresh_token") != "refresh1":
                return self.reply(400, {"error": "invalid_grant", "error_description": "bad refresh token"})
            return self.reply(200, {"access_token": "access2", "expires_in": 3600})
        auth = self.headers.get("Authorization", "")
        if auth not in ("Bearer access1", "Bearer access2"):
            return self.reply(401, {"error": {"status": 401, "message": "bad token"}})
        p = p.removeprefix("/v1")
        if p == "/search":
            kinds, query = q["type"][0].split(","), q["q"][0]
            if int(q["limit"][0]) > 10:
                return self.reply(400, {"error": {"status": 400, "message": "Invalid limit"}})
            makers = {"track": lambda i: track(i, f"{query} {i}"), "artist": artist, "album": album, "playlist": playlist}
            out = {k + "s": paged(makers[k], q, 35 if len(kinds) == 1 else 3) for k in kinds}
            if "playlist" in kinds:
                out["playlists"]["items"].append(None)
            return self.reply(200, out)
        if p == "/me/playlists":
            return self.reply(200, paged(playlist, q, 4))
        if p == "/me/tracks":
            return self.reply(200, paged(lambda i: {"track": track(i)}, q, 130))
        if p == "/me/albums":
            return self.reply(200, paged(lambda i: {"album": album(i)}, q, 3))
        if p == "/me/top/tracks":
            return self.reply(200, paged(track, q, 5))
        if p == "/me/top/artists":
            return self.reply(200, paged(artist, q, 5))
        if p == "/me/player/recently-played":
            return self.reply(200, {"items": [{"track": track(i)} for i in range(4)]})
        if p == "/me/player/queue":
            return self.reply(200, {"currently_playing": track(0), "queue": [track(1), track(2)]})
        if p.startswith("/playlists/pl1/"):
            return self.reply(403, {"error": {"status": 403, "message": "Forbidden"}})
        if p.startswith("/playlists/") and p.endswith("/items"):
            return self.reply(200, paged(lambda i: {"item": track(i + 10)}, q, 3))
        if p.startswith("/albums/") and p.endswith("/tracks"):
            return self.reply(200, paged(track, q, 6))
        if p.startswith("/artists/"):
            return self.reply(200, paged(album, q, 14))
        def dev(id):
            return {"id": id, "name": devices[id], "type": "Computer", "is_active": state["active"] and state["on"] == id,
                    "volume_percent": state["volume"]}
        if p == "/me/player/devices":
            return self.reply(200, {"devices": [dev(id) for id in devices]})
        if p == "/me/player" and self.command == "GET":
            if not state["active"]:
                return self.reply(204)
            return self.reply(200, {"is_playing": state["playing"], "progress_ms": state["progress"], "device": dev(shown()),
                                    "shuffle_state": state["shuffle"], "repeat_state": state["repeat"],
                                    "item": track(int(state["uri"].rsplit("t", 1)[1]))})
        if p == "/me/player" and self.command == "PUT":
            data = json.loads(body)
            if data["device_ids"][0] not in devices:
                return self.reply(404, {"error": {"status": 404, "message": "Device not found"}})
            move_to(data["device_ids"][0])
            state["active"] = True
            if data.get("play"):
                state["playing"] = True
            return self.reply(204)
        if p == "/me/player/play":
            if not state["active"] and "device_id" not in q:
                return self.reply(404, {"error": {"status": 404, "message": "No active device", "reason": "NO_ACTIVE_DEVICE"}})
            target = q.get("device_id", [state["on"]])[0]
            if target not in devices:
                return self.reply(404, {"error": {"status": 404, "message": "Device not found"}})
            move_to(target)
            data = json.loads(body) if body else {}
            if data.get("uris"):
                state["uri"] = data["uris"][0]
            elif data.get("offset"):
                state["uri"] = data["offset"]["uri"]
            state.update(active=True, playing=True)
            return self.reply(204)
        if p == "/me/player/pause":
            state["playing"] = False
        elif p == "/me/player/volume":
            state["volume"] = int(q["volume_percent"][0])
        elif p == "/me/player/seek":
            state["progress"] = int(q["position_ms"][0])
        elif p == "/me/player/shuffle":
            state["shuffle"] = q["state"][0] == "true"
        elif p == "/me/player/repeat":
            state["repeat"] = q["state"][0]
        elif p not in ("/me/player/next", "/me/player/previous", "/me/player/queue", "/me/library"):
            return self.reply(404, {"error": {"status": 404, "message": "unknown endpoint"}})
        return self.reply(204)

    do_GET = do_PUT = do_POST = do_DELETE = handle_any

    def log_message(self, *a):
        pass

ThreadingHTTPServer(("127.0.0.1", int(sys.argv[1])), H).serve_forever()
