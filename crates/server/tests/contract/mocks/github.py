"""Stand-in for github.com and api.github.com: OAuth, REST user data and the sponsors GraphQL query.

The capture run aliases both hostnames to this container and points requests at the test CA.
A login picks its persona with `login_as=<name>` on the authorize URL; the code is the persona name.
"""
import json
import re
import ssl
import threading
from collections import Counter
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import parse_qs, urlencode, urlparse

PERSONAS = {
    "dave": {
        "user": {"login": "dave", "id": 1001, "name": "Dave Example", "email": "dave@example.test"},
        "emails": [{"email": "dave@example.test", "primary": True, "verified": True}],
        "sponsorships": [],
    },
    # $1 to the eligible account plus $10 elsewhere: the total passes a $5 minimum (B7)
    "erin": {
        "user": {"login": "erin", "id": 1002, "name": "Erin Example", "email": "erin@example.test"},
        "emails": [{"email": "erin@example.test", "primary": True, "verified": True}],
        "sponsorships": [("eugeny", 1), ("someone-else", 10)],
        "total": 11,
    },
    # Claims alice's address without verifying it (B10)
    "mallory": {
        "user": {"login": "mallory", "id": 1003, "name": "Mallory", "email": "alice@example.test"},
        "emails": [{"email": "alice@example.test", "primary": True, "verified": False}],
        "sponsorships": [],
    },
    "frank": {
        "user": {"login": "frank", "id": 1005, "name": "Frank Example", "email": "frank@example.test"},
        "emails": [{"email": "frank@example.test", "primary": True, "verified": True}],
        "sponsorships": [],
    },
    # alice's own GitHub account: verified address, so associating it is the intended behaviour
    "alice-gh": {
        "user": {"login": "alice-gh", "id": 1006, "name": "Alice Example", "email": "alice@example.test"},
        "emails": [{"email": "alice@example.test", "primary": True, "verified": True}],
        "sponsorships": [],
    },
    "carol-gh": {
        "user": {"login": "carol-gh", "id": 1004, "name": "Carol Example", "email": None},
        "emails": [
            {"email": "carol-old@example.test", "primary": False, "verified": True},
            {"email": "carol@example.test", "primary": True, "verified": True},
        ],
        "sponsorships": [("eugeny", 5)],
        "total": 5,
    },
}

hits = Counter()
lock = threading.Lock()


def persona_from_auth(header):
    token = (header or "").split()[-1] if header else ""
    return PERSONAS.get(token.replace("gho_", "", 1))


class Handler(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def send_json(self, status, body):
        data = json.dumps(body).encode()
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def record(self):
        host = self.headers.get("Host", "").split(":")[0]
        path = urlparse(self.path).path
        with lock:
            hits[f"{self.command} {host}{path}"] += 1
        return host, path

    def do_GET(self):
        host, path = self.record()
        url = urlparse(self.path)
        if path == "/_stats":
            return self.send_json(200, dict(hits))
        if host == "github.com" and path == "/login/oauth/authorize":
            q = parse_qs(url.query)
            persona = q.get("login_as", ["dave"])[0]
            target = q["redirect_uri"][0]
            sep = "&" if "?" in target else "?"
            self.send_response(302)
            self.send_header("Location", target + sep + urlencode({"code": persona, "state": q.get("state", [""])[0]}))
            self.end_headers()
            return
        persona = persona_from_auth(self.headers.get("Authorization"))
        if host == "api.github.com" and persona:
            if path == "/user":
                return self.send_json(200, persona["user"])
            if path == "/user/emails":
                return self.send_json(200, persona["emails"])
        self.send_json(404 if persona or host != "api.github.com" else 401, {"message": "Not Found"})

    def do_POST(self):
        host, path = self.record()
        length = int(self.headers.get("Content-Length") or 0)
        body = self.rfile.read(length).decode()
        if path == "/_reset":
            with lock:
                hits.clear()
            return self.send_json(200, {})
        if host == "github.com" and path == "/login/oauth/access_token":
            code = parse_qs(body).get("code", [""])[0]
            if code not in PERSONAS:
                return self.send_json(200, {"error": "bad_verification_code"})
            return self.send_json(200, {"access_token": f"gho_{code}", "token_type": "bearer", "scope": "read:user,user:email"})
        if host == "api.github.com" and path == "/graphql":
            persona = persona_from_auth(self.headers.get("Authorization"))
            if not persona:
                return self.send_json(401, {"message": "Bad credentials"})
            query = json.loads(body).get("query", "")
            after = re.search(r'after:\s*"c(\d+)"', query)
            index = int(after.group(1)) if after else 0
            items = persona["sponsorships"]
            nodes = [{"sponsorable": {"login": items[index][0]}, "tier": {"monthlyPriceInDollars": items[index][1]}}] if index < len(items) else []
            return self.send_json(200, {"data": {"viewer": {"sponsorshipsAsSponsor": {
                "pageInfo": {"startCursor": f"c{index}", "hasNextPage": index + 1 < len(items), "endCursor": f"c{index + 1}"},
                "totalRecurringMonthlyPriceInDollars": persona.get("total", 0),
                "nodes": nodes,
            }}}})
        self.send_json(404, {"message": "Not Found"})


def main():
    ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    ctx.load_cert_chain("/pki/github.pem", "/pki/github.key")
    tls = ThreadingHTTPServer(("0.0.0.0", 443), Handler)
    tls.socket = ctx.wrap_socket(tls.socket, server_side=True)
    # Plain port for the capture script to read /_stats without trusting the CA
    plain = ThreadingHTTPServer(("0.0.0.0", 8080), Handler)
    threading.Thread(target=plain.serve_forever, daemon=True).start()
    tls.serve_forever()


if __name__ == "__main__":
    main()
