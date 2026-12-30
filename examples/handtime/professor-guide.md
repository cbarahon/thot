# HandTime: guide for the professor

Read the [professor guide of Thot](../../docs/guides/professor.md) first.

## 1. Ask the students for three addresses

| Column | Address | Example |
| --- | --- | --- |
| `web_url` | The address of the web server, **with `http://`** and without a page | `http://1.2.3.4` or `http://ec2-1-2-3-4.compute-1.amazonaws.com` |
| `api_url` | The base URL of the contract, **with `/api/v1`** | `https://abc123.execute-api.us-east-1.amazonaws.com/prod/api/v1` |
| `contact_url` | The complete address that receives the contact form | `https://abc123.execute-api.us-east-1.amazonaws.com/prod/contact` |

The website is a virtual host called `handtime.com`, which is not in DNS. Thot connects to `web_url` and asks for that site, so the `server_name` of nginx must be `handtime.com`. To check it: `curl -H "Host: handtime.com" http://1.2.3.4/`. If your class uses another name, change `host_header` in `definition/assessment.yaml`.

Thot calls `contact_url` exactly as you write it. The activity requires the route `/contact`, in lower case. If a student used another one, such as `/contacto`, write that address: the form is tested in the same way and the student loses only 2 of the 10 points of this part. To change them, see `contact-route` in `definition/assessment.yaml`.

Only the standard ports are accepted: 80 for HTTP and 443 for HTTPS.

Each shop needs at least two products, one of them with 5 units or more.

## 2. Prepare the class

Create `instances/autumn/students.csv`:

```csv
student_id,name,email,web_url,api_url,contact_url
ana,Ana Example,ana@example.org,http://ec2-1-2-3-4.compute-1.amazonaws.com,https://abc123.execute-api.us-east-1.amazonaws.com/prod/api/v1,https://abc123.execute-api.us-east-1.amazonaws.com/prod/contact
```

```sh
thot instance prepare --instance autumn
thot validate --instance autumn
```

**An empty address gives 0 in the parts that need it.** `thot validate` lists the students without one: ask them before the run.

## 3. Run

**The AWS Academy laboratory of each student must be started**, and it stops after some hours. A shop that does not answer in time loses the points, because Thot cannot know the reason.

```sh
thot run --instance autumn --student ana    # try one first
thot run --instance autumn
thot status --watch
```

Thot asks for permission to use the Internet.

**The tests write in the databases of the students.** Each run sends one contact message and buys 2 units of one product. The customer is always `Thot Assessment`. Tell the students, and repeat the run as many times as you need: each one opens new sessions.

If the laboratory of one student was stopped, assess that student again in a new run:

```sh
thot run --instance autumn --student ana
```

## 4. Answer the six questions

Use the [worksheet](review_worksheet.md) and write one answer for each student and question:

```sh
thot review RUN_ID ana review-shop pass "Order confirmed in the browser"
```

An answer cannot be changed.

## 5. Read the results

```sh
thot report
thot report grades --all
```

If a check is not met, look at the output of its test in `runs/RUN_ID/`. For the amounts and the fields of the catalogue, `problems` says what is wrong, for example `total is 129.90, expected 259.80`.

| You see | Probable cause |
| --- | --- |
| Every test of the API fails with 403 or 404 | `api_url` is wrong: the stage or `/api/v1` is missing |
| `session-current` fails, and the cart too | The cookie is not accepted: look at its `Path` and `Domain`, or `Secure` on an HTTP address |
| `product` prints no `id` | No product has 5 units |
| Everything ends with code 6 | The laboratory is stopped, or a security group blocks the port |
| Pending, with code 102 or 103 | The address does not exist or refuses the connection. After solving it, use `thot run retry` |
| Pending in every student | The Internet connection of your computer |
