# Contracte de l'API REST RoomBook

HTTP API amb integració Lambda proxy (payload 2.0 recomanat). Les quatre rutes s'associen a la mateixa funció Lambda.

| Mètode | Ruta | Resposta correcta | Operació |
|---|---|---:|---|
| GET | `/rooms` | 200 | Llista sales actives |
| GET | `/rooms/{room_id}` | 200 | Consulta una sala |
| GET | `/reservations` | 200 | Llista reserves |
| POST | `/reservations` | 201 | Crea reserva |

## POST /reservations
```json
{
  "room_id": 2,
  "name": "Alex Example",
  "email": "alex@example.com",
  "date": "2030-05-20",
  "start_time": "10:00",
  "end_time": "11:00"
}
```

`GET /reservations` admet el paràmetre opcional `date=YYYY-MM-DD`.

## Errors
- 400 `INVALID_REQUEST`: dades o formats incorrectes.
- 404 `ROOM_NOT_FOUND`: sala inexistent o inactiva.
- 404 `NOT_FOUND`: ruta desconeguda.
- 409 `ROOM_NOT_AVAILABLE`: solapament amb una reserva existent.
- 500 `INTERNAL_ERROR`: error intern; el detall tècnic queda als logs de Lambda.

Hi ha solapament si `existing_start < requested_end AND existing_end > requested_start`. Per tant, dues reserves consecutives són vàlides.
