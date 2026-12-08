# HandTime instructor review worksheet

Record one worksheet per student and activity run. Store screenshots or
exports in a course controlled location and refer to them by artifact ID; do
not place credentials, complete student identifiers or database records here.

| Review area | Evidence reference | Verdict / notes |
| --- | --- | --- |
| Elastic IP remains stable after restart |  |  |
| RDS creation and private EC2 connectivity |  |  |
| Lambda/API Gateway configuration |  |  |
| Contact PoC persistence demonstrated with synthetic data |  |  |
| CloudWatch API Gateway metrics and dashboard |  |  |
| Nginx exporter restricted to loopback |  |  |
| CloudWatch Agent metrics and log groups |  |  |
| Dashboard includes API Gateway, Lambda and Nginx metrics |  |  |
| Explanation: metrics versus logs |  |  |
| Explanation: cumulative counter versus instantaneous gauge |  |  |
| Explanation: exporter and CloudWatch Agent roles |  |  |
| Explanation: why Nginx and API Gateway request counts differ |  |  |

Automated POST checks in the synthetic fixture are reset by restarting the
fixture. Do not enable contact or order POST checks against student endpoints
until the activity owner approves payloads, idempotency, reset/cleanup and
permitted side effects.
