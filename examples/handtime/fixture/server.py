#!/usr/bin/env python3
"""Deterministic local HTTP fixture for HandTime assessment development."""

import argparse
import json
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer


PRODUCTS = [
    {"id": 1, "name": "Classic Watch", "price": 250},
    {"id": 2, "name": "Sport Watch", "price": 180},
]


class Handler(BaseHTTPRequestHandler):
    def send_body(self, status, body, content_type="application/json"):
        encoded = body.encode("utf-8")
        self.send_response(status)
        self.send_header("Content-Type", content_type)
        self.send_header("Content-Length", str(len(encoded)))
        self.end_headers()
        self.wfile.write(encoded)

    def do_GET(self):
        if self.path == "/session/start":
            self.send_response(200)
            self.send_header("Set-Cookie", "handtime_session=synthetic-value; Path=/; HttpOnly; SameSite=Lax")
            self.send_header("Content-Length", "0")
            self.end_headers()
        elif self.path == "/session/check":
            cookie = self.headers.get("Cookie", "")
            status = 200 if "handtime_session=synthetic-value" in cookie else 401
            self.send_body(status, json.dumps({"session": "present" if status == 200 else "missing"}))
        elif self.path == "/":
            self.send_body(200, "<html><title>HandTime</title><body>HandTime catalogue</body></html>", "text/html; charset=utf-8")
        elif self.path == "/products":
            self.send_body(200, json.dumps(PRODUCTS))
        elif self.path.startswith("/products/"):
            product_id = self.path.removeprefix("/products/")
            product = next((item for item in PRODUCTS if str(item["id"]) == product_id), None)
            self.send_body(200 if product else 404, json.dumps(product if product else {"error": "not_found"}))
        elif self.path == "/fixture/timeout":
            time.sleep(2)
            self.send_body(200, json.dumps({"ok": True}))
        elif self.path == "/fixture/oversized":
            self.send_body(200, "x" * (1024 * 1024), "text/plain")
        elif self.path == "/fixture/malformed-json":
            self.send_body(200, "{invalid json")
        else:
            self.send_body(404, json.dumps({"error": "not_found"}))

    def log_message(self, _format, *_args):
        return


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--host", default="127.0.0.1")
    parser.add_argument("--port", type=int, default=8080)
    args = parser.parse_args()
    server = ThreadingHTTPServer((args.host, args.port), Handler)
    print(f"HandTime fixture listening at http://{args.host}:{args.port}", flush=True)
    try:
        server.serve_forever()
    except KeyboardInterrupt:
        pass
    finally:
        server.server_close()


if __name__ == "__main__":
    main()
