"""Connection gateway admin port, stdlib only: TLS, the WebSocket handshake and one text frame.

MODE=ok answers the handshake and records the authorize-client message.
MODE=hang accepts TCP and TLS, then never answers (B13).
Received messages are listed as JSON on plain HTTP port 8080.
"""
import base64
import hashlib
import json
import os
import socket
import ssl
import struct
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

GUID = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11"
MODE = os.environ.get("MODE", "ok")
received = []


def read_frame(conn):
    head = conn.recv(2)
    if len(head) < 2:
        return None, None
    opcode = head[0] & 0x0F
    length = head[1] & 0x7F
    if length == 126:
        length = struct.unpack(">H", conn.recv(2))[0]
    elif length == 127:
        length = struct.unpack(">Q", conn.recv(8))[0]
    mask = conn.recv(4) if head[1] & 0x80 else b"\0\0\0\0"
    data = b""
    while len(data) < length:
        data += conn.recv(length - len(data))
    return opcode, bytes(b ^ mask[i % 4] for i, b in enumerate(data))


def handle(raw, ctx):
    try:
        conn = ctx.wrap_socket(raw, server_side=True)
    except (ssl.SSLError, OSError):
        raw.close()
        return
    try:
        if MODE == "hang":
            threading.Event().wait(600)
            return
        request = b""
        while b"\r\n\r\n" not in request:
            chunk = conn.recv(4096)
            if not chunk:
                return
            request += chunk
        key = next(
            line.split(b":", 1)[1].strip().decode()
            for line in request.split(b"\r\n")
            if line.lower().startswith(b"sec-websocket-key:")
        )
        accept = base64.b64encode(hashlib.sha1((key + GUID).encode()).digest()).decode()
        conn.sendall(
            "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n"
            f"Sec-WebSocket-Accept: {accept}\r\n\r\n".encode()
        )
        while True:
            opcode, data = read_frame(conn)
            if opcode is None:
                return
            if opcode == 0x1:
                received.append(json.loads(data))
            elif opcode == 0x8:
                conn.sendall(b"\x88" + bytes([len(data)]) + data)
                return
    finally:
        conn.close()


class Stats(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_GET(self):
        body = json.dumps(received).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.end_headers()
        self.wfile.write(body)

    def do_POST(self):
        received.clear()
        self.do_GET()


def main():
    ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    ctx.load_cert_chain(os.environ["CERT"], os.environ["KEY"])
    threading.Thread(target=ThreadingHTTPServer(("0.0.0.0", 8080), Stats).serve_forever, daemon=True).start()
    server = socket.create_server(("0.0.0.0", 1235))
    while True:
        raw, _ = server.accept()
        threading.Thread(target=handle, args=(raw, ctx), daemon=True).start()


if __name__ == "__main__":
    main()
