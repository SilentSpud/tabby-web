"""Records the Django backend's HTTP contract and reproduces the §3.6 bugs. Stdlib only, Python 3.12.

Runs inside the compose network (see run.sh). Writes:
  /fixtures/contract/<variant>/<case>.json  what the Rust backend must match
  /fixtures/bugs/<id>.json                  what Django does wrong today, and what Rust must do instead
Volatile values (tokens, dates, state, cookie values) are replaced with placeholders so reruns diff cleanly.
"""
import hashlib
import http.client
import json
import re
import shutil
import ssl
import sys
import time
from pathlib import Path
from urllib.parse import parse_qsl, quote, urlencode, urlsplit, urlunsplit

OUT = Path("/fixtures")
VERSION = "1.0.187-nightly.1"
ALICE = "a1" * 64
BOB = "b0" * 64

KEEP_HEADERS = [
    "content-type", "location", "content-security-policy", "x-frame-options", "access-control-allow-origin",
    "access-control-allow-credentials", "access-control-allow-methods", "access-control-allow-headers",
    "access-control-max-age", "access-control-expose-headers", "vary", "allow", "referrer-policy",
    "x-content-type-options", "cross-origin-opener-policy", "cache-control", "content-disposition",
    "www-authenticate", "strict-transport-security",
]
VOLATILE_PARAMS = {"state", "nonce", "code", "req", "back", "redirect_state"}


# ---- normalisation -------------------------------------------------------------------------------------------

def scrub_text(s):
    s = s.replace(ALICE, "<alice-token>").replace(BOB, "<bob-token>")
    s = re.sub(r"\b[0-9a-f]{128}\b", "<sync-token>", s)
    s = re.sub(r"\b[0-9a-f]{64}\b", "<hex64>", s)
    s = re.sub(r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(\.\d+)?(Z|[+-]\d\d:\d\d)?", "<datetime>", s)
    s = re.sub(r"\(\d{4}-\d\d-\d\d\)", "(<date>)", s)
    return s


def scrub(value):
    if isinstance(value, str):
        return scrub_text(value)
    if isinstance(value, list):
        return [scrub(v) for v in value]
    if isinstance(value, dict):
        return {k: scrub(v) for k, v in value.items()}
    return value


def scrub_url(url):
    parts = urlsplit(url)
    query = [(k, f"<{k}>" if k in VOLATILE_PARAMS else scrub_text(v)) for k, v in parse_qsl(parts.query, keep_blank_values=True)]
    return urlunsplit(parts._replace(query=urlencode(query, safe="<>/:")))


def parse_set_cookie(raw):
    name, _, rest = raw.partition("=")
    value, *attrs = rest.split(";")
    out = {"name": name.strip(), "value": "" if value.strip() in ("", '""') else "<value>", "attributes": {}}
    for attr in attrs:
        k, _, v = attr.strip().partition("=")
        k = k.lower()
        out["attributes"][k] = "<date>" if k == "expires" else (v if v else True)
    return out


# ---- HTTP --------------------------------------------------------------------------------------------------

class Response:
    def __init__(self, status, headers, body, elapsed):
        self.status, self.headers, self.body, self.elapsed = status, headers, body, elapsed

    def header(self, name):
        return next((v for k, v in self.headers if k.lower() == name), None)

    def cookies(self):
        return [parse_set_cookie(v) for k, v in self.headers if k.lower() == "set-cookie"]

    def json(self):
        return json.loads(self.body)

    def summary(self):
        out = {"status": self.status, "headers": {}}
        for name in KEEP_HEADERS:
            values = [v for k, v in self.headers if k.lower() == name]
            if values:
                v = values[0] if len(values) == 1 else values
                out["headers"][name] = scrub_url(v) if name == "location" else v
        cookies = self.cookies()
        if cookies:
            out["set_cookie"] = cookies
        ctype = self.header("content-type") or ""
        if "json" in ctype and self.body:
            out["body"] = scrub(self.json())
        elif "text/html" in ctype and self.body:
            text = self.body.decode(errors="replace")
            title = re.search(r"<title>\s*(.*?)\s*</title>", text, re.S)
            out["body_html"] = {"title": title.group(1).strip() if title else None, "length": len(self.body),
                                "sha256": hashlib.sha256(self.body).hexdigest()}
        elif self.body:
            out["body_bytes"] = {"length": len(self.body), "sha256": hashlib.sha256(self.body).hexdigest()}
        return out


class Client:
    """One browser-ish user: a cookie jar per host, no automatic redirects."""

    def __init__(self, host, auth=None):
        self.host = host
        self.auth = auth
        self.jar = {}

    def cookie(self, name, host=None):
        return self.jar.get(host or self.host, {}).get(name)

    def request(self, method, url, headers=None, body=None, json_body=None, timeout=30, host=None):
        if url.startswith("http"):
            parts = urlsplit(url)
            host, scheme = parts.netloc, parts.scheme
            target = urlunsplit(("", "", parts.path or "/", parts.query, ""))
        else:
            host, scheme, target = host or self.host, "http", url
        headers = dict(headers or {})
        if self.auth and host == self.host and "Authorization" not in headers:
            headers["Authorization"] = f"Bearer {self.auth}"
        jar = self.jar.setdefault(host.split(":")[0], {})
        if jar:
            headers["Cookie"] = "; ".join(f"{k}={v}" for k, v in jar.items())
        if json_body is not None:
            body = json.dumps(json_body).encode()
            headers["Content-Type"] = "application/json"
        if isinstance(body, str):
            body = body.encode()
        if scheme == "https":
            conn = http.client.HTTPSConnection(host, timeout=timeout, context=ssl._create_unverified_context())
        else:
            conn = http.client.HTTPConnection(host, timeout=timeout)
        started = time.monotonic()
        try:
            conn.request(method, target, body=body, headers=headers)
            resp = conn.getresponse()
            data = resp.read()
        finally:
            conn.close()
        response = Response(resp.status, resp.getheaders(), data, time.monotonic() - started)
        for c in response.cookies():
            raw = next(v for k, v in response.headers if k.lower() == "set-cookie" and v.startswith(c["name"] + "="))
            value = raw.split(";", 1)[0].split("=", 1)[1]
            if value in ("", '""'):
                jar.pop(c["name"], None)
            else:
                jar[c["name"]] = value
        return response

    def get(self, url, **kw):
        return self.request("GET", url, **kw)

    def csrf_headers(self):
        token = self.cookie("XSRF-TOKEN")
        return {"X-XSRF-TOKEN": token} if token else {}


def describe_request(method, path, auth=None, headers=None, body=None):
    out = {"method": method, "path": scrub_url(path)}
    if auth:
        out["auth"] = auth
    if headers:
        out["headers"] = {k: "<csrf-token>" if k == "X-XSRF-TOKEN" else scrub_text(v)
                          for k, v in headers.items() if k != "Cookie"}
    if body is not None:
        out["body"] = scrub(body)
    return out


# ---- recording ---------------------------------------------------------------------------------------------

written = []


def write(path, data):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(data, indent=2, sort_keys=False) + "\n")
    written.append(str(path.relative_to(OUT)))


class Variant:
    """One backend configuration. Also records the order of everything sent to it, logins included, in
    _sequence.json, so a replay rebuilds the same server state (ids, sessions) before each case."""

    def __init__(self, name, host, note):
        self.name, self.host, self.note = name, host, note
        self.steps = []
        self.clients = {}

    def label(self, client):
        return self.clients.setdefault(id(client), f"c{len(self.clients) + 1}")

    def login(self, client, provider, persona, next_url, record_as):
        self.steps.append({"login": {"client": self.label(client), "provider": provider, "persona": persona,
                                     "next": next_url, "case": record_as}})

    def save_sequence(self):
        write(OUT / "contract" / self.name / "_sequence.json", {"variant": self.name, "note": self.note, "steps": self.steps})

    def case(self, name, client, method, path, auth=None, headers=None, json_body=None, raw_body=None, note=None):
        headers = dict(headers or {})
        sent = dict(headers)
        if client.auth and "Authorization" not in sent:
            sent["Authorization"] = "Bearer " + client.auth
        if client.jar.get(self.host):
            sent["Cookie"] = "; ".join(sorted(client.jar[self.host]))
        r = client.request(method, path, headers=headers, json_body=json_body, body=raw_body)
        self.steps.append({"case": name, "client": self.label(client)})
        record = {"variant": self.name, "case": name, "client": self.label(client)}
        if note:
            record["note"] = note
        record["request"] = describe_request(method, path, auth, {k: v for k, v in sent.items() if k != "Cookie"},
                                             json_body if json_body is not None else raw_body)
        if sent.get("Cookie"):
            record["request"]["cookies"] = sent["Cookie"].split("; ")
        record["response"] = r.summary()
        write(OUT / "contract" / self.name / f"{name}.json", record)
        return r


def bug(bug_id, title, reproduced, observed, expected, note=None):
    data = {"id": bug_id, "title": title, "reproduced": reproduced, "observed": observed, "expected": expected}
    if note:
        data["note"] = note
    write(OUT / "bugs" / f"{bug_id}.json", data)
    print(f"  {bug_id}: {'reproduced' if reproduced else 'NOT reproduced'} - {title}")


# ---- login flows -------------------------------------------------------------------------------------------

def follow_until(client, url, stop_host, steps=None, form=None, limit=15):
    """Follows redirects across hosts until one points at stop_host."""
    for _ in range(limit):
        parts = urlsplit(url)
        if parts.hostname == stop_host:
            return url
        r = client.get(url)
        if steps is not None:
            steps.append({"host": parts.hostname, "path": parts.path, "status": r.status})
        if r.status in (301, 302, 303, 307):
            loc = r.header("location")
            url = loc if loc.startswith("http") else f"{parts.scheme}://{parts.netloc}{loc}"
            continue
        if r.status == 200 and form and b'name="password"' in r.body:
            r = client.request("POST", url, body=urlencode(form), headers={"Content-Type": "application/x-www-form-urlencoded"})
            if steps is not None:
                steps.append({"host": parts.hostname, "path": parts.path, "status": r.status, "form": "login"})
            loc = r.header("location")
            url = loc if loc.startswith("http") else f"{parts.scheme}://{parts.netloc}{loc}"
            continue
        raise RuntimeError(f"stuck at {url}: {r.status} {r.body[:300]!r}")
    raise RuntimeError("too many redirects")


def github_login(variant, client, persona, next_url=None, record_as=None):
    start = "/api/1/auth/social/login/github/" + (f"?next={quote(next_url, safe='')}" if next_url else "")
    variant.login(client, "github", persona, next_url, record_as)
    r = client.get(start)
    assert r.status == 302, (r.status, r.body[:300])
    authorize = r.header("location") + "&login_as=" + persona
    callback = follow_until(client, authorize, variant.host)
    parts = urlsplit(callback)
    target = parts.path + "?" + parts.query
    if record_as:
        r = variant.case(record_as, client, "GET", target, auth="github callback")
        variant.steps.pop()  # the login step above already stands for this case
        return r
    return client.get(target)


def github_stats(reset=False):
    c = http.client.HTTPConnection("github", 8080, timeout=10)
    c.request("POST" if reset else "GET", "/_reset" if reset else "/_stats", body=b"" if reset else None)
    data = json.loads(c.getresponse().read())
    c.close()
    return data


def gateway_received(host):
    c = http.client.HTTPConnection(host, 8080, timeout=10)
    c.request("GET", "/")
    data = json.loads(c.getresponse().read())
    c.close()
    return data


# ---- the contract ------------------------------------------------------------------------------------------

def same_origin():
    v = Variant("same-origin", "tabby", "No FRONTEND_URL: one host serves the UI and the API")
    print("same-origin")
    anon = Client("tabby")
    for name, path in [("index-root", "/"), ("index-login", "/login"), ("index-app", "/app"), ("index-about", "/about"),
                       ("index-about-features", "/about/features"), ("terminal", "/terminal"), ("demo", "/demo")]:
        v.case(name, anon, "GET", path)
    index = anon.get("/").body.decode()
    asset = re.search(r'src="(/static/[^"]+)"', index).group(1)
    v.case("static-asset", anon, "GET", asset, note="First script tag of index.html; the hash query string is the build id")
    v.case("static-missing", anon, "GET", "/static/does-not-exist.js")
    v.case("app-dist-file", anon, "GET", f"/app-dist/{VERSION}/tabby-web-container/package.json")
    v.case("app-dist-missing", anon, "GET", f"/app-dist/{VERSION}/tabby-web-container/nope.js")
    v.case("app-dist-unknown-version", anon, "GET", "/app-dist/0.0.0/tabby-web-container/package.json")
    v.case("providers", anon, "GET", "/api/1/auth/providers")
    v.case("versions", anon, "GET", "/api/1/versions")
    v.case("versions-trailing-slash", anon, "GET", "/api/1/versions/")
    v.case("user-anonymous", anon, "GET", "/api/1/user")
    v.case("user-put-anonymous", anon, "PUT", "/api/1/user", json_body={"custom_connection_gateway": "x"})
    v.case("configs-anonymous", anon, "GET", "/api/1/configs")
    v.case("config-anonymous", anon, "GET", "/api/1/configs/1")
    v.case("configs-post-anonymous", anon, "POST", "/api/1/configs", json_body={"name": "x"})
    v.case("gateways-choose-none", anon, "POST", "/api/1/gateways/choose", json_body={})
    v.case("logout-anonymous", anon, "POST", "/api/1/auth/logout")
    v.case("social-login-no-slash", anon, "GET", "/api/1/auth/social/login/oidc")
    v.case("social-login-oidc", Client("tabby"), "GET", "/api/1/auth/social/login/oidc/")
    v.case("social-login-github", Client("tabby"), "GET", "/api/1/auth/social/login/github/")
    v.case("social-login-unconfigured", Client("tabby"), "GET", "/api/1/auth/social/login/gitlab/",
           note="Backend installed but has no key or secret")
    v.case("social-login-unknown", Client("tabby"), "GET", "/api/1/auth/social/login/nope/")
    v.case("social-complete-no-session", Client("tabby"), "GET", "/api/1/auth/social/complete/github/?code=dave&state=x",
           note="Callback without the login's session: state can't be checked")
    v.case("not-found-api", anon, "GET", "/api/1/nope")
    v.case("not-found", anon, "GET", "/nope")
    v.case("admin", anon, "GET", "/admin/")
    v.case("options-configs", anon, "OPTIONS", "/api/1/configs")

    alice = Client("tabby", auth=ALICE)
    v.case("user-bearer", alice, "GET", "/api/1/user", auth="bearer alice")
    v.case("user-query-token", Client("tabby"), "GET", f"/api/1/user?auth_token={ALICE}", auth="query alice")
    v.case("user-bearer-invalid", Client("tabby", auth="f" * 128), "GET", "/api/1/user", auth="bearer unknown")
    v.case("user-bearer-wrong-scheme", Client("tabby"), "GET", "/api/1/user", auth="token alice",
           headers={"Authorization": f"Token {ALICE}"})
    v.case("user-put", alice, "PUT", "/api/1/user", auth="bearer alice",
           json_body={"custom_connection_gateway": "wss://gw.example.test", "custom_connection_gateway_token": "gwtoken"})
    v.case("user-put-readonly-fields", alice, "PUT", "/api/1/user", auth="bearer alice",
           json_body={"id": 99, "username": "renamed", "is_pro": False},
           note="id and username are read-only; is_pro is computed")
    v.case("user-put-clear-gateway", alice, "PUT", "/api/1/user", auth="bearer alice",
           json_body={"custom_connection_gateway": None, "custom_connection_gateway_token": None})
    v.case("user-put-bad-active-config", alice, "PUT", "/api/1/user", auth="bearer alice", json_body={"active_config": 999})
    v.case("configs-list", alice, "GET", "/api/1/configs", auth="bearer alice")
    v.case("config-get", alice, "GET", "/api/1/configs/1", auth="bearer alice")
    v.case("config-get-other-user", alice, "GET", "/api/1/configs/3", auth="bearer alice")
    v.case("config-get-missing", alice, "GET", "/api/1/configs/999", auth="bearer alice")
    v.case("config-get-non-numeric", alice, "GET", "/api/1/configs/abc", auth="bearer alice")
    v.case("config-create", alice, "POST", "/api/1/configs", auth="bearer alice",
           json_body={"name": "Created", "content": '{"x": 1}', "last_used_with_version": VERSION})
    v.case("config-create-unnamed", alice, "POST", "/api/1/configs", auth="bearer alice", json_body={})
    v.case("config-create-user-ignored", alice, "POST", "/api/1/configs", auth="bearer alice",
           json_body={"name": "Owned", "user": 2}, note="user is read-only: the row belongs to the caller")
    v.case("config-create-invalid", alice, "POST", "/api/1/configs", auth="bearer alice", json_body=["not", "an", "object"])
    v.case("config-create-long-version", alice, "POST", "/api/1/configs", auth="bearer alice",
           json_body={"name": "x", "last_used_with_version": "9" * 40})
    v.case("config-create-form-encoded", alice, "POST", "/api/1/configs", auth="bearer alice",
           raw_body="name=Form", headers={"Content-Type": "application/x-www-form-urlencoded"})
    v.case("config-put", alice, "PUT", "/api/1/configs/4", auth="bearer alice",
           json_body={"name": "Created renamed", "content": "{}"})
    v.case("config-put-missing-name", alice, "PUT", "/api/1/configs/4", auth="bearer alice", json_body={"content": "{}"})
    v.case("config-patch", alice, "PATCH", "/api/1/configs/1", auth="bearer alice", json_body={"content": '{"theme": "light"}'})
    v.case("config-patch-other-user", alice, "PATCH", "/api/1/configs/3", auth="bearer alice", json_body={"content": "{}"})
    v.case("config-delete", alice, "DELETE", "/api/1/configs/5", auth="bearer alice")
    v.case("config-delete-other-user", alice, "DELETE", "/api/1/configs/3", auth="bearer alice")
    v.case("config-delete-active", alice, "DELETE", "/api/1/configs/1", auth="bearer alice",
           note="Deleting the active config: active_config becomes null (SET_NULL)")
    v.case("user-after-active-delete", alice, "GET", "/api/1/user", auth="bearer alice")
    v.case("logout-bearer", alice, "POST", "/api/1/auth/logout", auth="bearer alice",
           note="Token requests never persist a session, so this is a no-op for the token")
    v.case("user-bearer-after-logout", alice, "GET", "/api/1/user", auth="bearer alice")

    # Session flow, through the GitHub stand-in (generic OIDC can't log in on this version: B14)
    frank = Client("tabby")
    login = github_login(v, frank, "frank", record_as="github-complete-new-user")
    assert login.status == 302, login.status
    v.case("user-session", frank, "GET", "/api/1/user", auth="session frank")
    v.case("user-put-session-no-csrf", frank, "PUT", "/api/1/user", auth="session frank",
           json_body={"custom_connection_gateway": "wss://x"})
    v.case("user-put-session-csrf", frank, "PUT", "/api/1/user", auth="session frank", headers=frank.csrf_headers(),
           json_body={"custom_connection_gateway": "wss://x"})
    v.case("configs-list-session-new-user", frank, "GET", "/api/1/configs", auth="session frank")
    v.case("config-create-session-no-csrf", frank, "POST", "/api/1/configs", auth="session frank", json_body={"name": "f"})
    v.case("config-create-session-csrf", frank, "POST", "/api/1/configs", auth="session frank",
           headers=frank.csrf_headers(), json_body={"name": "Frank main"})
    v.case("logout-session-no-csrf", frank, "POST", "/api/1/auth/logout", auth="session frank")
    v.case("logout-session-csrf", frank, "POST", "/api/1/auth/logout", auth="session frank", headers=frank.csrf_headers())
    v.case("user-after-logout", frank, "GET", "/api/1/user", auth="none (logged out)")

    again = Client("tabby")
    github_login(v, again, "frank", record_as="github-complete-returning-user")
    v.case("user-session-returning", again, "GET", "/api/1/user", auth="session frank",
           note="Same id as the first login: (github, id) matched")

    nxt = Client("tabby")
    github_login(v, nxt, "frank", next_url="/app", record_as="github-complete-next-relative")

    seeded = Client("tabby")
    github_login(v, seeded, "alice-gh", record_as="github-complete-email-match")
    v.case("user-session-email-match", seeded, "GET", "/api/1/user", auth="session alice",
           note="associate_by_email: the seeded alice (id 1) gets the GitHub link, no new user")

    link = Client("tabby")
    github_login(v, link, "frank")
    github_login(v, link, "carol-gh", record_as="github-complete-connect")
    v.case("user-session-github-connected", link, "GET", "/api/1/user", auth="session frank",
           note="A logged-in user adds a second GitHub login; github_username comes from the first row")
    github_login(v, link, "alice-gh", record_as="github-complete-already-associated")
    v.case("user-session-after-conflict", link, "GET", "/api/1/user", auth="session frank?",
           note="alice-gh belongs to alice: social_core raises AuthAlreadyAssociated")
    v.save_sequence()


def split(name, host, frontend, note):
    v = Variant(name, host, note)
    print(name)
    anon = Client(host)
    v.case("index-root", anon, "GET", "/")
    v.case("index-app", anon, "GET", "/app")
    v.case("terminal", anon, "GET", "/terminal")
    v.case("providers-cors", anon, "GET", "/api/1/auth/providers", headers={"Origin": frontend})
    v.case("preflight-user", anon, "OPTIONS", "/api/1/user",
           headers={"Origin": frontend, "Access-Control-Request-Method": "PUT",
                    "Access-Control-Request-Headers": "content-type,x-xsrf-token"})
    v.case("preflight-disallowed-header", anon, "OPTIONS", "/api/1/user",
           headers={"Origin": frontend, "Access-Control-Request-Method": "PUT",
                    "Access-Control-Request-Headers": "x-custom"})
    alice = Client(host, auth=ALICE)
    v.case("user-cors-frontend", alice, "GET", "/api/1/user", auth="bearer alice", headers={"Origin": frontend})
    v.case("user-cors-tabby-sh", alice, "GET", "/api/1/user", auth="bearer alice", headers={"Origin": "https://tabby.sh"})
    v.case("user-cors-other-origin", alice, "GET", "/api/1/user", auth="bearer alice", headers={"Origin": "https://evil.test"})
    frank = Client(host)
    github_login(v, frank, "frank", record_as="github-complete")
    v.case("user-session", frank, "GET", "/api/1/user", auth="session frank", headers={"Origin": frontend})
    v.case("user-put-session-csrf", frank, "PUT", "/api/1/user", auth="session frank",
           headers={"Origin": frontend, "Referer": frontend + "/app", **frank.csrf_headers()},
           json_body={"custom_connection_gateway": "wss://x"})
    v.save_sequence()


# ---- bugs ------------------------------------------------------------------------------------------------

BUGS = Variant("bugs", "tabby-bugs", "Clean same-origin backend for the bug reproductions")


def bugs():
    print("bugs")
    anon = Client("tabby")

    # B1: version and path are joined onto local storage unchecked
    observed = []
    leaked = False
    for path in [f"/app-dist/{VERSION}/..%2F..%2F..%2Fetc%2Fpasswd", "/app-dist/%2E%2E/etc%2Fpasswd",
                 f"/app-dist/{VERSION}/tabby-web-container%2F..%2F..%2F..%2Fetc%2Fhostname"]:
        r = anon.get(path)
        hit = r.status == 200 and (r.body.startswith(b"root:") or len(r.body) < 64)
        leaked |= hit
        observed.append({"request": {"method": "GET", "path": path}, "status": r.status,
                         "body_starts_with": r.body[:5].decode(errors="replace") if hit and r.body.startswith(b"root:") else None,
                         "file_outside_storage_served": hit})
    bug("B1", "app-dist path traversal reads files outside APP_DIST_STORAGE", leaked, observed,
        {"status": [400, 404], "rule": "reject '..', absolute paths, backslashes and NUL in version and path"})

    # B2: DEBUG=False turns debug on
    r = Client("tabby-debug-false").get("/nope")
    text = r.body.decode(errors="replace")
    debug_page = "URLconf" in text or "DEBUG = True" in text
    bug("B2", "DEBUG=False enables Django debug pages", debug_page,
        {"variant": "tabby-debug-false (DEBUG=False)", "request": {"method": "GET", "path": "/nope"}, "status": r.status,
         "debug_page": debug_page, "lists_urlconf": "URLconf" in text},
        {"status": 404, "rule": "DEBUG parses 1/true/yes/on only; no debug page for DEBUG=False"})

    # B3: open redirect after login. Each payload is a known way past a naive host check
    payloads = [
        ("tabby-bugs", "https://evil.test/x", "/"),
        ("tabby-bugs", "//evil.test/x", "/"),
        ("tabby-bugs", "///evil.test/x", "/"),
        ("tabby-bugs", "http://tabby-bugs@evil.test/x", "/"),
        # These three pass social_core's check; only Django's redirect encoding keeps them on the site
        ("tabby-bugs", "/\\evil.test/x", "/"),
        ("tabby-bugs", "\\evil.test/x", "/"),
        ("tabby-bugs", "https:evil.test/x", "/"),
        ("tabby-bugs", "/app", "/app"),
        # social_core rejects the frontend's own host on split deployments; Rust allows it
        ("tabby-split", "https://frontend.test/app", "https://frontend.test/app"),
    ]
    cases = []
    escaped = False
    for host, nxt, expected in payloads:
        r = github_login(Variant(host, host, ""), Client(host), "frank", next_url=nxt)
        loc = r.header("location") or ""
        # How a browser resolves it: backslashes count as slashes in http(s) URLs
        target = urlsplit(loc.replace("\\", "/")).netloc
        leaves = target not in ("", host, "frontend.test")
        escaped |= leaves
        cases.append({"variant": host, "next": nxt, "final_status": r.status, "final_location": loc,
                      "leaves_site": leaves, "expected_location": expected})
    bug("B3", "next sends users to any host after login", escaped,
        {"request": "GET /api/1/auth/social/login/github/?next=<next>, then the GitHub login", "cases": cases},
        {"rule": "next is used only if it is a path starting with one '/', not '//', with no backslash anywhere, "
                 "or an absolute http(s) URL whose host is this server, FRONTEND_URL or BACKEND_URL. Anything "
                 "else falls back to LOGIN_REDIRECT_URL. Compare each case's final_location with expected_location"},
        note="Not a bug: social_core's sanitize_redirect compares hosts literally, so ALLOWED_REDIRECT_HOSTS = ['*'] "
             "allows no extra host at all. Three host-less payloads do pass that check (/\\evil, \\evil, "
             "https:evil); Django's redirect then percent-encodes them into a path or query string. A Rust port "
             "copying only the host check would let them through, hence the stricter rule")

    # B4: gateway certificate never verified
    r1 = Client("tabby-gw").request("POST", "/api/1/gateways/choose", json_body={})
    got1 = gateway_received("gateway-selfsigned")
    r2 = Client("tabby-gw-ca").request("POST", "/api/1/gateways/choose", json_body={})
    got2 = gateway_received("gateway-trusted")
    leaked = (r1.status == 200 and any(m.get("_") == "authorize-client" for m in got1)) or \
             (r2.status == 200 and any(m.get("_") == "authorize-client" for m in got2))
    bug("B4", "Gateway admin TLS accepts any certificate and any hostname", leaked, [
        {"variant": "tabby-gw: no CONNECTION_GATEWAY_AUTH_CA, gateway cert self-signed", "status": r1.status,
         "body": scrub(r1.json()) if r1.status == 200 else r1.body.decode(errors="replace")[:200],
         "gateway_received_token": any(m.get("_") == "authorize-client" for m in got1)},
        {"variant": "tabby-gw-ca: CA set, gateway reached as gateway-wronghost, cert names gateway-trusted",
         "status": r2.status, "gateway_received_token": any(m.get("_") == "authorize-client" for m in got2)},
    ], {"status": 503, "body": {"detail": "No connection gateways available."},
        "rule": "verify against the CA or system roots, with hostname checks"})

    # B6 before B5: both edit bob. The frontend PUTs the whole user object, so these do too
    bob = Client("tabby-bugs", auth=BOB)
    me = bob.get("/api/1/user").json()
    r = bob.request("PUT", "/api/1/user", json_body={**me, "active_config": 1})
    bug("B6", "active_config accepts another user's config", r.status == 200 and r.json().get("active_config") == 1,
        {"request": describe_request("PUT", "/api/1/user", "bearer bob", body={"...": "bob's own fields", "active_config": 1}),
         "note": "config 1 belongs to alice", "status": r.status, "body": scrub(r.json())},
        {"status": 400, "rule": "active_config must be one of the caller's configs"})

    # B5: bob copies alice's sync token; the duplicate resolves to whichever row comes first
    me = bob.get("/api/1/user").json()
    r = bob.request("PUT", "/api/1/user", json_body={**me, "config_sync_token": ALICE})
    as_alice = Client("tabby-bugs", auth=ALICE).get("/api/1/user")
    bob_again = Client("tabby-bugs", auth=BOB).get("/api/1/user")
    shared = r.status == 200 and r.json().get("config_sync_token") == ALICE
    bug("B5", "config_sync_token is writable and not unique", shared, {
        "steps": [
            {"request": describe_request("PUT", "/api/1/user", "bearer bob", body={"...": "bob's own fields", "config_sync_token": ALICE}),
             "status": r.status, "config_sync_token_now": scrub(r.json().get("config_sync_token")) if r.status == 200 else None},
            {"request": describe_request("GET", "/api/1/user", "bearer alice's token"), "status": as_alice.status,
             "username": as_alice.json().get("username") if as_alice.status == 200 else None},
            {"request": describe_request("GET", "/api/1/user", "bearer bob's old token"), "status": bob_again.status},
        ]}, {"rule": "config_sync_token is read-only (ignored on PUT); tokens are unique; constant-time lookup"},
        note="Two users now share one token; TokenMiddleware's filter().first() picks one of them. Bob's old token is dead")

    # B7: total across all sponsorships instead of the eligible one
    erin = Client("tabby-sponsors")
    github_login(Variant("sponsors", "tabby-sponsors", ""), erin, "erin")
    r = erin.get("/api/1/user")
    body = r.json() if r.status == 200 else {}
    bug("B7", "Sponsor check uses the total of all sponsorships", body.get("is_sponsor") is True, {
        "variant": "tabby-sponsors (eligible: eugeny, minimum $5)",
        "persona": "erin: $1/month to eugeny, $10/month to someone else",
        "status": r.status, "is_sponsor": body.get("is_sponsor"), "is_pro": body.get("is_pro")},
        {"is_sponsor": False, "is_pro": False, "rule": "compare each eligible sponsorship's tier.monthlyPriceInDollars"})

    # B8: non-sponsor result never cached
    dave = Client("tabby-sponsors")
    github_login(Variant("sponsors", "tabby-sponsors", ""), dave, "dave")
    github_stats(reset=True)
    statuses = [dave.get("/api/1/user").status for _ in range(3)]
    calls = github_stats().get("POST api.github.com/graphql", 0)
    nomin = Client("tabby-sponsors-nomin")
    github_login(Variant("sponsors-nomin", "tabby-sponsors-nomin", ""), nomin, "erin")
    r = nomin.get("/api/1/user")
    bug("B8", "Sponsor cache misses on False; no minimum makes /api/1/user fail", calls >= 3 or r.status == 500, [
        {"variant": "tabby-sponsors", "persona": "dave, no sponsorships",
         "requests": "GET /api/1/user x3 within the 30 s cache window", "statuses": statuses, "graphql_calls": calls},
        {"variant": "tabby-sponsors-nomin (eligible set, GITHUB_SPONSORS_MIN_PAYMENT unset)",
         "persona": "erin, sponsors eugeny", "status": r.status},
    ], {"graphql_calls": 1, "status": 200, "rule": "cache both outcomes; the minimum defaults to 0"})

    # B9: GA failure path raises inside except
    r = Client("tabby-ga").get("/")
    bug("B9", "GAMiddleware's logging.exception() call raises", r.status == 500,
        {"variant": "tabby-ga (GA_ID set, no route to Google)", "request": {"method": "GET", "path": "/"},
         "status": r.status},
        {"status": 200, "rule": "GA removed"},
        note=None if r.status == 500 else "pyga swallowed the network error here, so the except branch never ran")

    # B10: unverified email takes over an account
    mallory = Client("tabby-bugs")
    github_login(BUGS, mallory, "mallory")
    r = mallory.get("/api/1/configs")
    names = [c["name"] for c in r.json()] if r.status == 200 else []
    bug("B10", "associate_by_email trusts an unverified provider email", "Alice main" in names, {
        "persona": "mallory: GitHub account whose public, unverified email is alice@example.test",
        "request": {"method": "GET", "path": "/api/1/configs", "auth": "session from mallory's GitHub login"},
        "status": r.status, "config_names_visible": names},
        {"logged_in_as": "a new user, or refused", "rule": "associate only on a verified email (§3.4)"})

    # B11: token in the query string
    r = Client("tabby-bugs").get(f"/api/1/configs?auth_token={ALICE}")
    bug("B11", "?auth_token= puts the sync token in URLs", r.status == 200, {
        "request": {"method": "GET", "path": "/api/1/configs?auth_token=<alice-token>"}, "status": r.status,
        "referrer_policy": r.header("referrer-policy")},
        {"status": 200, "rule": "still accepted; redacted from request logs; Referrer-Policy: same-origin"},
        note="The URL itself is the problem (proxy and access logs); gunicorn here logs no access lines, so the leak "
             "is shown by acceptance, not by a log line")

    # B12: SameSite on http split deployments
    c = Client("tabby-split-http")
    r = github_login(Variant("split-http", "tabby-split-http", ""), c, "frank")
    cookies = {x["name"]: x["attributes"] for x in r.cookies()}
    session = cookies.get("sessionid", {})
    broken = str(session.get("samesite", "")).lower() == "none" and not session.get("secure")
    bug("B12", "SameSite=None without Secure on http split deployments", broken,
        {"variant": "tabby-split-http (FRONTEND_URL=http://frontend.test)", "set_cookie": r.cookies()},
        {"rule": "SameSite=None only with https; otherwise Lax"},
        note=None if broken else "Not as described: SESSION_COOKIE_SAMESITE = None makes Django omit the attribute, "
             "so browsers apply Lax. Both cookies get Domain=<frontend host>, which only works when the backend is "
             "under that host, i.e. same-site, where Lax is enough. Rust: Lax everywhere, Secure on https")

    # B15: a second GitHub link breaks /api/1/user for good
    two = Client("tabby-bugs")
    github_login(BUGS, two, "dave")
    github_login(BUGS, two, "carol-gh")
    r = two.get("/api/1/user")
    bug("B15", "A user with two GitHub logins gets 500 from /api/1/user", r.status == 500, {
        "steps": "GitHub login as dave, then Settings → connect GitHub as carol-gh, then GET /api/1/user",
        "status": r.status},
        {"status": 200, "rule": "sponsor check over every GitHub link (any qualifies); github_username from the oldest"},
        note="check_is_sponsor calls social_auth.get(provider='github'), which raises MultipleObjectsReturned. "
             "Settings offers 'Connect a GitHub account' whatever is already linked, so any user can do this. "
             "It also locks out a user whose email matched a second GitHub account (B10)")

    # B14: the generic OIDC button points at a backend that doesn't exist
    providers = Client("tabby").get("/api/1/auth/providers").json()
    r = Client("tabby").get("/api/1/auth/social/login/oidc/")
    bug("B14", "Generic OIDC login 404s: social-core 4.1.0's OpenIdConnectAuth has no backend name",
        r.status == 404 and any(p["id"] == "oidc" for p in providers),
        {"providers_lists_oidc": any(p["id"] == "oidc" for p in providers),
         "request": {"method": "GET", "path": "/api/1/auth/social/login/oidc/"}, "status": r.status},
        {"status": 302, "rule": "a working generic OIDC login; uid = userinfo sub"},
        note="OpenIdConnectAuth.name is '' in the locked 4.1.0, so social_django can't find 'oidc'. No database built "
             "from the lockfile holds oidc rows, so the Rust port has no legacy oidc uids to match")

    # B13: no timeout on a silent gateway
    try:
        r = Client("tabby-gw-hang").request("POST", "/api/1/gateways/choose", json_body={}, timeout=45)
        outcome = {"status": r.status, "seconds": round(r.elapsed)}
    except Exception as e:  # noqa: BLE001 - the failure mode is the observation
        outcome = {"error": type(e).__name__, "detail": str(e)[:200]}
    slow = "error" in outcome or outcome.get("seconds", 0) > 10 or outcome.get("status") == 500
    bug("B13", "A silent gateway costs ~20 s and a 500; the other gateways are never tried", slow,
        {"variant": "tabby-gw-hang (gateway accepts TLS, never answers)", "outcome": outcome},
        {"status": 503, "max_seconds": 6, "rule": "5 s timeout per gateway"})


def main():
    for sub in ("contract", "bugs"):
        shutil.rmtree(OUT / sub, ignore_errors=True)
    same_origin()
    split("split-https", "tabby-split", "https://frontend.test", "FRONTEND_URL=https://frontend.test, BACKEND_URL set")
    split("split-http", "tabby-split-http", "http://frontend.test", "FRONTEND_URL=http://frontend.test")
    bugs()
    print(f"{len(written)} files written")


if __name__ == "__main__":
    try:
        main()
    except Exception:
        import traceback
        traceback.print_exc()
        sys.exit(1)
