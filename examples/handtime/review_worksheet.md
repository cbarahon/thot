# HandTime review worksheet

These are the parts that Thot cannot see from outside. Each section is one question of the assessment. Decide `pass` or `fail`, and write the reason in the note:

```sh
thot review RUN_ID STUDENT_ID review-shop pass "Order confirmed in the browser"
```

Do not write passwords, keys or data of real customers in the notes: they are saved with the run.

## `review-shop` (3 points)

In the browser, on the student's website:

- [ ] The catalogue shows name, description and price, and keeps the design of HandTime
- [ ] The cart keeps its products on another page, and shows subtotals and total
- [ ] The purchase shows a summary, asks for contact and delivery data, and confirms the order
- [ ] The contact form shows a message after SEND
- [ ] Errors are clear and show no Python, SQL or AWS details

## `review-database` (2 points)

In MySQL:

- [ ] The contact message of `Thot Assessment` is stored, with the date set by the server
- [ ] The order is stored with its lines and prices
- [ ] A price changed in MySQL appears in the catalogue, and the old order keeps its price

## `review-infrastructure` (1 point)

In the AWS console:

- [ ] The Elastic IP is the same after restarting EC2
- [ ] RDS accepts connections only from EC2 and Lambda
- [ ] The API operations go through API Gateway and Lambda, and the browser never connects to MySQL

## `review-monitoring` (2 points)

In CloudWatch:

- [ ] The dashboard shows API Gateway requests, Lambda invocations, and Nginx connections and requests
- [ ] The log groups `HandTime/Nginx/Access` and `HandTime/Nginx/Error` receive data
- [ ] `/nginx_status` and port 9113 do not answer from the Internet

## `review-documentation` (1 point)

- [ ] It has the data model, architecture, endpoints, Lambda functions, sessions, tests and problems found
- [ ] It has no passwords, keys or other secrets, also in the code

## `review-explanation` (1 point)

Ask the student to explain some of these:

- [ ] The path of a request from the browser to MySQL and back
- [ ] How a session is created and kept
- [ ] The difference between metrics and logs, and between a counter and a current value
- [ ] What the exporter and CloudWatch Agent do
- [ ] Why Nginx and API Gateway count different numbers of requests
