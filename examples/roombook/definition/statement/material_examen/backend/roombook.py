import json
import os
import re
from datetime import datetime
import pymysql
from pymysql.cursors import DictCursor

def response(code, body):
    return {"statusCode": code, "headers": {
        "Content-Type": "application/json; charset=utf-8",
        "Access-Control-Allow-Origin": os.environ.get("CORS_ORIGIN", "*"),
        "Access-Control-Allow-Headers": "Content-Type",
        "Access-Control-Allow-Methods": "GET,POST,OPTIONS"
    }, "body": json.dumps(body, default=str, ensure_ascii=False)}

def connect():
    required = ("DB_HOST", "DB_NAME", "DB_USER", "DB_PASSWORD")
    missing = [k for k in required if not os.environ.get(k)]
    if missing:
        raise RuntimeError("Falten variables d'entorn: " + ", ".join(missing))
    return pymysql.connect(host=os.environ["DB_HOST"], user=os.environ["DB_USER"],
        password=os.environ["DB_PASSWORD"], database=os.environ["DB_NAME"],
        port=int(os.environ.get("DB_PORT", "3306")), connect_timeout=5,
        read_timeout=8, write_timeout=8, cursorclass=DictCursor,
        autocommit=False, charset="utf8mb4")

def route(event):
    method = (event.get("requestContext", {}).get("http", {}).get("method")
              or event.get("httpMethod") or "GET").upper()
    path = event.get("rawPath") or event.get("path") or "/"
    path = re.sub(r"/+", "/", path)
    return method, path.rstrip("/") or "/"

def get_rooms(db, room_id=None):
    with db.cursor() as cur:
        if room_id is None:
            cur.execute("SELECT id,name,description,location,capacity FROM rooms WHERE active=TRUE ORDER BY id")
            return cur.fetchall()
        cur.execute("SELECT id,name,description,location,capacity FROM rooms WHERE id=%s AND active=TRUE", (room_id,))
        return cur.fetchone()

def get_reservations(db, params):
    date = (params or {}).get("date")
    sql = """SELECT r.id,r.room_id,rm.name AS room_name,r.name,r.email,
             r.reservation_date AS date,r.start_time,r.end_time,r.status
             FROM reservations r JOIN rooms rm ON rm.id=r.room_id
             WHERE r.status='confirmed'"""
    args = []
    if date:
        try:
            datetime.strptime(date, "%Y-%m-%d")
        except ValueError:
            raise ValueError("El paràmetre date ha de tenir el format YYYY-MM-DD.")
        sql += " AND r.reservation_date=%s"
        args.append(date)
    sql += " ORDER BY r.reservation_date,r.start_time,rm.name"
    with db.cursor() as cur:
        cur.execute(sql, args)
        return cur.fetchall()

def create_reservation(db, payload):
    fields = ("room_id","name","email","date","start_time","end_time")
    missing = [f for f in fields if payload.get(f) in (None,"")]
    if missing:
        raise ValueError("Falten camps obligatoris: " + ", ".join(missing))
    try:
        room_id = int(payload["room_id"])
        day = datetime.strptime(str(payload["date"]), "%Y-%m-%d").date()
        start = datetime.strptime(str(payload["start_time"]), "%H:%M").time()
        end = datetime.strptime(str(payload["end_time"]), "%H:%M").time()
    except (TypeError, ValueError):
        raise ValueError("Identificador, data o hora amb un format incorrecte.")
    name, email = str(payload["name"]).strip(), str(payload["email"]).strip()
    if not name or len(name)>120:
        raise ValueError("El nom és obligatori i no pot superar 120 caràcters.")
    if not re.fullmatch(r"[^@\s]+@[^@\s]+\.[^@\s]+", email) or len(email)>180:
        raise ValueError("L'adreça de correu electrònic no és vàlida.")
    if end <= start:
        raise ValueError("L'hora de finalització ha de ser posterior a l'hora d'inici.")
    try:
        with db.cursor() as cur:
            # Bloqueig de la sala durant la comprovació per evitar reserves simultànies solapades.
            cur.execute("SELECT id FROM rooms WHERE id=%s AND active=TRUE FOR UPDATE", (room_id,))
            if not cur.fetchone():
                db.rollback()
                return 404, {"error":{"code":"ROOM_NOT_FOUND","message":"La sala no existeix o no està activa."}}
            cur.execute("""SELECT id FROM reservations WHERE room_id=%s AND reservation_date=%s
                AND status='confirmed' AND start_time<%s AND end_time>%s LIMIT 1""",
                (room_id, day, end, start))
            if cur.fetchone():
                db.rollback()
                return 409, {"error":{"code":"ROOM_NOT_AVAILABLE","message":"La sala ja està reservada en aquesta franja horària."}}
            cur.execute("""INSERT INTO reservations(room_id,name,email,reservation_date,start_time,end_time)
                VALUES(%s,%s,%s,%s,%s,%s)""", (room_id,name,email,day,start,end))
            rid = cur.lastrowid
        db.commit()
        return 201, {"reservation":{"id":rid,"room_id":room_id,"name":name,"email":email,
            "date":day.isoformat(),"start_time":start.strftime("%H:%M"),
            "end_time":end.strftime("%H:%M"),"status":"confirmed"},
            "message":"Reserva creada correctament."}
    except Exception:
        db.rollback()
        raise

def lambda_handler(event, context):
    method, path = route(event)
    if method == "OPTIONS":
        return response(204, {})
    db = None
    try:
        db = connect()
        if method == "GET" and path == "/rooms":
            return response(200, {"rooms":get_rooms(db)})
        match = re.fullmatch(r"/rooms/(\d+)", path)
        if method == "GET" and match:
            room = get_rooms(db, int(match.group(1)))
            if not room:
                return response(404, {"error":{"code":"ROOM_NOT_FOUND","message":"La sala no existeix o no està activa."}})
            return response(200, {"room":room})
        if method == "GET" and path == "/reservations":
            return response(200, {"reservations":get_reservations(db,event.get("queryStringParameters") or {})})
        if method == "POST" and path == "/reservations":
            try:
                raw = event.get("body") or "{}"
                if event.get("isBase64Encoded"):
                    import base64
                    raw = base64.b64decode(raw).decode("utf-8")
                payload = json.loads(raw)
            except (json.JSONDecodeError, UnicodeDecodeError):
                return response(400, {"error":{"code":"INVALID_JSON","message":"El cos no és un JSON vàlid."}})
            status, result = create_reservation(db,payload)
            return response(status,result)
        return response(404, {"error":{"code":"NOT_FOUND","message":"Endpoint no trobat."}})
    except ValueError as exc:
        if db: db.rollback()
        return response(400, {"error":{"code":"INVALID_REQUEST","message":str(exc)}})
    except Exception as exc:
        if db: db.rollback()
        print(json.dumps({"level":"ERROR","message":"Error processant petició RoomBook",
                          "exception":str(exc),"path":path,"method":method},ensure_ascii=False))
        return response(500, {"error":{"code":"INTERNAL_ERROR","message":"S'ha produït un error intern."}})
    finally:
        if db: db.close()
