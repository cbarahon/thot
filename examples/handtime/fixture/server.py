#!/usr/bin/env python3
"""Invented HandTime shops to try the assessment. No AWS service is used.

The first part of the path chooses the shop:

  /complete  follows the whole API contract
  /faulty    works, but with the mistakes listed in FAULTS
  /contact   has only the website and the contact form (phases 1 and 2)

The contact form also works in /contacto, a route that the contract does not have.

Everything is kept in memory and is lost when the program stops.
"""

import argparse
import json
import secrets
import threading
from datetime import datetime, timezone
from decimal import Decimal
from http.cookies import SimpleCookie
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import parse_qs, unquote, urlsplit

FAULTS = """
prices are numbers instead of text
the category filter is ignored
PATCH adds to the quantity instead of replacing it
the total of an order ignores the quantities
any session can read any order
negative quantities are accepted
the stock is not checked
"""

PAGES = {
    "/": "<html><title>HandTime</title><body>HandTime catalogue</body></html>",
    "/contact.html": '<html><title>HandTime</title><body><form id="contact"><input name="message"></form></body></html>',
}


class ApiError(Exception):
    def __init__(self, status, code, message):
        super().__init__(message)
        self.status, self.code, self.message = status, code, message


def now():
    return datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")


def is_text(value):
    return isinstance(value, str) and value.strip() != ""


class Shop:
    def __init__(self, faulty=False, api=True):
        self.faulty, self.api = faulty, api
        self.sessions, self.orders, self.messages = {}, {}, []
        self.products = [
            self.product("watch-001", "Classic Silver", "analog", "129.90", 0),
            self.product("watch-002", "Classic Gold", "analog", "249.95", 1000),
            self.product("watch-003", "Sport Black", "digital", "89.50", 1000),
        ]

    @staticmethod
    def product(identifier, name, category, price, stock):
        return {
            "id": identifier, "name": name, "description": f"Rellotge {name}", "category": category,
            "price": price, "currency": "EUR", "stock": stock,
            "image_url": f"/images/{identifier}.jpg", "active": True,
        }

    def public(self, product):
        return {**product, "price": float(product["price"])} if self.faulty else product

    def find(self, identifier):
        product = next((p for p in self.products if p["id"] == identifier), None)
        if product is None:
            raise ApiError(404, "PRODUCT_NOT_FOUND", "The product does not exist.")
        return product

    def session(self, token):
        if token not in self.sessions:
            raise ApiError(401, "SESSION_REQUIRED", "There is no valid session.")
        return self.sessions[token]

    def lines(self, cart):
        result = []
        for identifier, quantity in cart.items():
            product = self.find(identifier)
            result.append({
                "product_id": identifier, "name": product["name"], "unit_price": product["price"],
                "quantity": quantity, "subtotal": str(Decimal(product["price"]) * quantity),
            })
        return result

    def catalogue(self, query):
        def number(name, default, highest):
            try:
                value = int(query.get(name, default))
            except ValueError:
                value = 0
            if not 1 <= value <= highest:
                raise ApiError(400, "INVALID_PARAMETER", f"{name} is not valid.")
            return value

        page, limit = number("page", 1, 10**6), number("limit", 20, 100)
        text, category = query.get("q", "").lower(), query.get("category")
        found = [
            p for p in self.products
            if text in (p["name"] + p["description"]).lower()
            and (self.faulty or category in (None, p["category"]))
        ]
        first = (page - 1) * limit
        return {
            "items": [self.public(p) for p in found[first:first + limit]],
            "pagination": {
                "page": page, "limit": limit, "total_items": len(found),
                "total_pages": -(-len(found) // limit),
            },
        }

    def quantity(self, body, product, already=0):
        quantity = body.get("quantity")
        if type(quantity) is not int or quantity == 0 or (quantity < 0 and not self.faulty):
            raise ApiError(422, "INVALID_QUANTITY", "The quantity must be a positive whole number.")
        if quantity + already > product["stock"] and not self.faulty:
            raise ApiError(409, "INSUFFICIENT_STOCK", "The requested quantity is not available.")
        return quantity + already

    def order(self, session, body, key):
        if key and key in session["keys"]:
            return session["keys"][key]
        if not session["cart"]:
            raise ApiError(409, "EMPTY_CART", "The cart is empty.")
        customer, address = body.get("customer"), body.get("shipping_address")
        if (
            not isinstance(customer, dict) or not isinstance(address, dict)
            or not all(is_text(customer.get(field)) for field in ("name", "email"))
            or not all(is_text(address.get(field)) for field in ("line1", "city", "postal_code", "country"))
        ):
            raise ApiError(422, "INVALID_CUSTOMER", "The contact or delivery data is not complete.")
        lines = self.lines(session["cart"])
        amounts = [Decimal(line["unit_price" if self.faulty else "subtotal"]) for line in lines]
        for line in lines:
            self.find(line["product_id"])["stock"] -= line["quantity"]
        order = {
            "id": f"ord_{secrets.token_hex(8)}", "status": "created", "created_at": now(),
            "items": lines, "total": str(sum(amounts)), "currency": "EUR",
        }
        self.orders[order["id"]] = (session, order)
        session["cart"].clear()
        if key:
            session["keys"][key] = order
        return order

    def answer(self, method, path, query, body, token, key):
        """Return the status, the JSON answer and the new cookie of one request."""
        if method == "POST" and path in ("/contact", "/contacto"):
            if not all(is_text(body.get(field)) for field in ("name", "phone", "email", "message")):
                raise ApiError(400, "INVALID_CONTACT", "Name, phone, email and message are necessary.")
            self.messages.append({**body, "received_at": now()})
            return 201, {"success": True, "message": "El missatge s'ha rebut correctament."}, None
        route = path.removeprefix("/api/v1")
        if not self.api or route == path:
            raise ApiError(404, "NOT_FOUND", "This address does not exist.")
        parts = route.strip("/").split("/")
        if (method, route) == ("GET", "/products"):
            return 200, self.catalogue(query), None
        if method == "GET" and parts[0] == "products" and len(parts) == 2:
            return 200, self.public(self.find(parts[1])), None
        if (method, route) == ("POST", "/sessions"):
            token = secrets.token_urlsafe(24)
            self.sessions[token] = {
                "public": {"id": f"sess_{secrets.token_hex(6)}", "created_at": now()}, "cart": {}, "keys": {},
            }
            return 201, {"session": self.sessions[token]["public"]}, token
        session = self.session(token)
        cart = session["cart"]
        if (method, route) == ("GET", "/sessions/current"):
            return 200, {"session": session["public"]}, None
        if (method, route) == ("GET", "/cart"):
            lines = self.lines(cart)
            total = sum((Decimal(line["subtotal"]) for line in lines), Decimal("0.00"))
            return 200, {
                "items": lines, "total_items": sum(cart.values()), "total": str(total), "currency": "EUR",
            }, None
        if (method, route) == ("POST", "/cart/items"):
            product = self.find(body.get("product_id"))
            cart[product["id"]] = self.quantity(body, product, cart.get(product["id"], 0))
            item = {"product_id": product["id"], "quantity": cart[product["id"]]}
            return 201, {"item": item, "message": "Product added to cart"}, None
        if parts[:2] == ["cart", "items"] and len(parts) == 3 and method in ("PATCH", "DELETE"):
            if parts[2] not in cart:
                raise ApiError(404, "ITEM_NOT_FOUND", "The product is not in the cart.")
            if method == "DELETE":
                del cart[parts[2]]
                return 204, None, None
            already = cart[parts[2]] if self.faulty else 0
            cart[parts[2]] = self.quantity(body, self.find(parts[2]), already)
            item = {"product_id": parts[2], "quantity": cart[parts[2]]}
            return 200, {"item": item, "message": "Cart item updated"}, None
        if (method, route) == ("POST", "/orders"):
            return 201, {"order": self.order(session, body, key)}, None
        if method == "GET" and parts[0] == "orders" and len(parts) == 2:
            owner, order = self.orders.get(parts[1], (None, None))
            if order and (owner is session or self.faulty):
                return 200, {"order": order}, None
            raise ApiError(404, "ORDER_NOT_FOUND", "The order does not exist.")
        raise ApiError(404, "NOT_FOUND", "This address does not exist.")


SHOPS = {"complete": Shop(), "faulty": Shop(faulty=True), "contact": Shop(api=False)}
LOCK = threading.Lock()


class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def reply(self, status, body=b"", kind="application/json", cookie=None):
        self.send_response(status)
        if status != 204:
            self.send_header("Content-Type", kind)
            self.send_header("Content-Length", str(len(body)))
        if cookie:
            # A real shop uses HTTPS and adds Secure. This server has only HTTP.
            self.send_header("Set-Cookie", f"handtime_session={cookie}; HttpOnly; SameSite=Lax; Path=/")
        self.end_headers()
        self.wfile.write(body)

    def handle_request(self):
        size = int(self.headers.get("Content-Length") or 0)
        if size > 65536:
            self.close_connection = True
            return self.reply(413)
        raw = self.rfile.read(size)
        address = urlsplit(self.path)
        name, _, rest = unquote(address.path).lstrip("/").partition("/")
        path, shop = "/" + rest, SHOPS.get(name)
        if shop is None:
            return self.reply(404, b"Use /complete, /faulty or /contact\n", "text/plain")
        if self.command == "GET" and path in PAGES:
            return self.reply(200, PAGES[path].encode(), "text/html; charset=utf-8")
        try:
            body = json.loads(raw) if raw else {}
            if not isinstance(body, dict):
                raise ValueError
        except ValueError:
            error = {"error": {"code": "INVALID_JSON", "message": "The body is not a JSON object."}}
            return self.reply(400, json.dumps(error).encode())
        cookie = SimpleCookie(self.headers.get("Cookie", "")).get("handtime_session")
        query = {key: values[-1] for key, values in parse_qs(address.query).items()}
        new_cookie = None
        try:
            with LOCK:
                status, answer, new_cookie = shop.answer(
                    self.command, path, query, body, cookie and cookie.value,
                    self.headers.get("Idempotency-Key"),
                )
        except ApiError as error:
            status, answer = error.status, {"error": {"code": error.code, "message": error.message}}
        self.reply(status, b"" if answer is None else json.dumps(answer).encode(), cookie=new_cookie)

    do_GET = do_POST = do_PATCH = do_DELETE = handle_request


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--host", default="127.0.0.1")
    parser.add_argument("--port", type=int, default=8080)
    args = parser.parse_args()
    server = ThreadingHTTPServer((args.host, args.port), Handler)
    print(f"HandTime shops at http://{args.host}:{args.port}/complete", flush=True)
    try:
        server.serve_forever()
    except KeyboardInterrupt:
        pass
    finally:
        server.server_close()


if __name__ == "__main__":
    main()
