# Invented HandTime shops

[`server.py`](server.py) needs only Python. It keeps everything in memory and uses no AWS service. It contains three shops:

| Address | Shop | `automatic` grade |
| --- | --- | ---: |
| `/complete` | Follows the whole contract | 10 |
| `/faulty` | Works, with the seven mistakes listed in `FAULTS` | 7.69 |
| `/contact` | Only the website and the contact form | 1.25 |

## Look at it

```sh
python3 examples/handtime/fixture/server.py
curl http://127.0.0.1:8080/faulty/api/v1/products
```

## Use it with Thot

Thot only calls public addresses on ports 80 and 443, so it refuses `127.0.0.1:8080`. Start the server on a disposable computer with a public address, such as an EC2 instance, and close it afterwards:

```sh
sudo python3 server.py --host 0.0.0.0 --port 80
```

Use this `students.csv`, with the address of your computer:

```csv
student_id,name,web_url,api_url,contact_url
complete,Complete,http://ADDRESS/complete,http://ADDRESS/complete/api/v1,http://ADDRESS/complete/contact
faulty,Faulty,http://ADDRESS/faulty,http://ADDRESS/faulty/api/v1,http://ADDRESS/faulty/contact
contact,Contact only,http://ADDRESS/contact,http://ADDRESS/contact/api/v1,http://ADDRESS/contact/contact
```

The form also works in `/contacto`. Write that route in a `contact_url` to see the points that a student loses: `complete` goes from 10 to 9.75.

`automatic` is the grade without your reviews. The cookie has no `Secure` attribute because the server uses HTTP. The shops of the students use HTTPS and need it.
