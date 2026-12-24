#!/usr/bin/env python3
"""Deterministic, idempotent local REST fixture for the HandTime assessment."""

import argparse
import json
import hashlib
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import parse_qs, urlsplit

PRODUCTS = [
    {"id": "watch-classic", "name": "Classic Watch", "price": "250.00", "currency": "EUR"},
    {"id": "watch-sport", "name": "Sport Watch", "price": "180.00", "currency": "EUR"},
]
SESSIONS = {}
REQUESTS = []


def session_id(handler):
    for value in handler.headers.get("Cookie", "").split(";"):
        name, _, token = value.strip().partition("=")
        if name == "handtime_session":
            return token
    return "anonymous"


class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def reply(self, status, value=None, content_type="application/json", cookie=None):
        body = b"" if value is None else (value if isinstance(value, bytes) else json.dumps(value, separators=(",", ":")).encode())
        self.send_response(status)
        self.send_header("Content-Type", content_type)
        self.send_header("Content-Length", str(len(body)))
        if cookie:
            self.send_header("Set-Cookie", f"handtime_session={cookie}; Path=/; HttpOnly; SameSite=Lax")
        self.end_headers()
        if body:
            self.wfile.write(body)

    def read_body(self):
        size = int(self.headers.get("Content-Length", "0"))
        if size > 65536:
            return None
        if size == 0:
            return {}
        raw = self.rfile.read(size)
        if self.headers.get("Content-Type", "").startswith("application/x-www-form-urlencoded"):
            return {k: v[-1] for k, v in parse_qs(raw.decode("utf-8", "replace")).items()}
        try:
            return json.loads(raw)
        except (json.JSONDecodeError, UnicodeDecodeError):
            return None

    def record(self):
        REQUESTS.append({"method": self.command, "path": urlsplit(self.path).path, "session": session_id(self)})

    def do_GET(self):
        self.record()
        parsed = urlsplit(self.path)
        query = parse_qs(parsed.query)
        path = parsed.path
        if path == "/fixture/requests":
            return self.reply(200, {"count": len(REQUESTS), "requests": REQUESTS})
        if path == "/fixture/timeout":
            time.sleep(2)
            return self.reply(200, {"ok": True})
        if path == "/fixture/oversized":
            return self.reply(200, b"x" * (9 * 1024 * 1024), "text/plain")
        if path == "/fixture/malformed-json":
            return self.reply(200, b"{invalid json")
        if path == "/":
            return self.reply(200, "<html><title>HandTime</title><body>HandTime catalogue</body></html>", "text/html; charset=utf-8")
        if path in ("/product.html", "/contact.html", "/cart.html"):
            return self.reply(200, f"<html><body>HandTime {path[1:-5]}</body></html>", "text/html; charset=utf-8")
        if path == "/api/v1/products":
            items = PRODUCTS
            if query.get("q"):
                items = [p for p in items if query["q"][0].lower() in p["name"].lower()]
            page = int(query.get("page", ["1"])[0])
            limit = int(query.get("limit", [str(len(items))])[0])
            start = (page - 1) * limit
            return self.reply(200, {"items": items[start:start + limit], "pagination": {"page": page, "limit": limit, "total_items": len(items)}})
        if path.startswith("/api/v1/products/"):
            product = next((p for p in PRODUCTS if p["id"] == path.rsplit("/", 1)[-1]), None)
            return self.reply(200, product) if product else self.reply(404, {"error": {"code": "not_found"}})
        if path == "/api/v1/sessions/current":
            session = SESSIONS.get(session_id(self))
            return self.reply(200, {"session": {"id": session_id(self)}}) if session else self.reply(401, {"error": {"code": "session_required"}})
        if path == "/api/v1/cart":
            session = SESSIONS.get(session_id(self), {"cart": [], "orders": {}})
            total = sum(item["quantity"] for item in session["cart"])
            return self.reply(200, {"items": session["cart"], "total_items": total, "total": "0.00" if total == 0 else str(total), "currency": "EUR"})
        if path.startswith("/api/v1/orders/"):
            session = SESSIONS.get(session_id(self), {"orders": {}})
            order = session.get("orders", {}).get(path.rsplit("/", 1)[-1])
            return self.reply(200, {"order": order}) if order else self.reply(404, {"error": {"code": "not_found"}})
        return self.reply(404, {"error": {"code": "not_found"}})

    def do_POST(self):
        self.record()
        body = self.read_body()
        if body is None:
            return self.reply(400, {"error": {"code": "invalid_body"}})
        key = session_id(self)
        idempotency = self.headers.get("Idempotency-Key")
        if self.path == "/api/v1/sessions":
            token = idempotency or f"session-{len(SESSIONS) + 1}"
            SESSIONS.setdefault(token, {"cart": [], "orders": {}, "idempotency": {}})
            return self.reply(201, {"session": {"id": token}}, cookie=token)
        session = SESSIONS.setdefault(key, {"cart": [], "orders": {}, "idempotency": {}})
        if self.path == "/api/v1/cart/items":
            if not isinstance(body, dict) or body.get("product_id") not in [p["id"] for p in PRODUCTS] or not isinstance(body.get("quantity"), int) or body["quantity"] < 1:
                return self.reply(422, {"error": {"code": "invalid_quantity"}})
            if idempotency and idempotency in session["idempotency"]:
                return self.reply(200, session["idempotency"][idempotency])
            item = {"product_id": body["product_id"], "quantity": body["quantity"]}
            session["cart"] = [row for row in session["cart"] if row["product_id"] != body["product_id"]] + [item]
            result = {"item": item}
            if idempotency:
                session["idempotency"][idempotency] = result
            return self.reply(201, result)
        if self.path == "/api/v1/orders":
            if idempotency and idempotency in session["idempotency"]:
                return self.reply(200, session["idempotency"][idempotency])
            identity = json.dumps({"session": key, "body": body}, sort_keys=True, separators=(",", ":"))
            order_id = idempotency or "order-" + hashlib.sha256(identity.encode()).hexdigest()[:16]
            if order_id in session["orders"]:
                return self.reply(200, {"order": session["orders"][order_id]})
            if not session["cart"]:
                return self.reply(409, {"error": {"code": "empty_cart"}})
            order = {"id": order_id, "items": session["cart"]}
            result = {"order": order}
            session["orders"][order_id] = order
            session["cart"] = []
            if idempotency:
                session["idempotency"][idempotency] = result
            return self.reply(201, result)
        if self.path == "/contact":
            identity = json.dumps(body, sort_keys=True, separators=(",", ":"))
            token = idempotency or "contact-" + hashlib.sha256(identity.encode()).hexdigest()[:16]
            if token not in session["idempotency"]:
                result = {"accepted": isinstance(body, dict) and bool(body.get("message")), "submission_id": token}
                session["idempotency"][token] = result
            return self.reply(201, session["idempotency"][token])
        return self.reply(404, {"error": {"code": "not_found"}})

    def do_PATCH(self):
        self.record()
        body = self.read_body()
        key = session_id(self)
        session = SESSIONS.get(key)
        product_id = urlsplit(self.path).path.rsplit("/", 1)[-1]
        if not session or not isinstance(body, dict) or not isinstance(body.get("quantity"), int) or body["quantity"] < 1:
            return self.reply(422, {"error": {"code": "invalid_quantity"}})
        for item in session["cart"]:
            if item["product_id"] == product_id:
                item["quantity"] = body["quantity"]
                return self.reply(200, {"item": item})
        return self.reply(404, {"error": {"code": "not_found"}})

    def do_DELETE(self):
        self.record()
        key = session_id(self)
        session = SESSIONS.get(key)
        product_id = urlsplit(self.path).path.rsplit("/", 1)[-1]
        if session:
            session["cart"] = [item for item in session["cart"] if item["product_id"] != product_id]
        self.send_response(204)
        self.send_header("Content-Length", "0")
        self.end_headers()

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
