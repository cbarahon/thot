# `network/nmap`

This standalone operation runs Nmap TCP connect and service detection and returns structured observations. It is available on Alpine and Debian guests only when the assessment explicitly selects a network operation, `platform.network.student_tests` is `allow`, and `platform.network.default` names an active isolated libvirt network. The KVM provider rejects a network containing a `<forward>` element. A registration or permissive setting alone does not attach a NIC; ordinary assessments remain disconnected.

Required parameter: `host`. Optional parameters: `ports` (comma-separated TCP ports and ranges), `top_ports` (1–65535, defaults to 1000), and `exclude_ports`. `ports` and `top_ports` cannot be combined. The legacy `exclude-ports` spelling is normalized by the planner; specifying both spellings is rejected. Inputs are validated before Nmap starts and passed as separate arguments.

Install `nmap` through the selected profile or platform preparation package list. The planner refuses the operation if it cannot establish that prerequisite. Nmap stdout and stderr captures are each limited to 1 MiB. The result includes host, selected port mode, parsed open TCP ports, bounded raw Nmap output and a truncation flag. A successful scan with no open ports is a completed measurement (exit 0). A missing executable is 101; network/helper failure is reported separately. Truncated Nmap output is not suitable for complete service inventory; checks should inspect `output_truncated`.

Example:

```yaml
- id: lab-services
  test: network/nmap
  parameters:
    host: service.lab
    ports: 22,8080-8081
    exclude_ports: 8081
```

Only scan services in an explicitly authorized isolated lab. Do not target student networks or public hosts.
