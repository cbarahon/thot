# `ssh/get_host_info`

This standalone operation reads the hostname, distribution, kernel, memory and root filesystem `df` output from one SSH host. It is available only on an explicitly selected isolated libvirt lab network. The planner also requires both `platform.guest_credentials: true` and system-owned `host.allow_guest_credentials: true`; these settings record the instructor and host authorization in the plan.

Required parameters are `user`, `credential_ref` and `trust_store_ref`. `host` defaults to `127.0.0.1`; `port` defaults to 2222. References contain only an identifier, never credential contents. The guest resolves them under `/etc/thot/credentials/` and `/etc/thot/ssh/known_hosts/`. Credential files must be regular root-owned files, group-readable by the operation-specific `thot-credentials` group, and not writable by group or others. Trust files must be regular, root-owned and read-only. No password argument, TOFU, run identifier or student identifier is used. OpenSSH enforces strict host-key checking against the supplied trust store.

The system image administrator must provision the files before sealing the baseline. For example, key `lab_ro` belongs at `/etc/thot/credentials/lab_ro`, owned by root with group ID 1002 (`thot-credentials` in the running guest) and mode `0640`; the matching known-hosts entry belongs at `/etc/thot/ssh/known_hosts/lab_hosts` and must identify the exact host and port. Storage directories must also be root-owned and not group- or world-writable. The account should be read-only and scoped to the isolated fixture. The SSH command has a 30-second deadline and captured streams are bounded to 1 MiB. Missing client or provisioned storage is an infrastructure prerequisite failure; changed host keys and authentication failures are surfaced without echoing credential material.

Example:

```yaml
- id: inspect-service
  test: ssh/get_host_info
  parameters:
    host: service.lab
    port: 2222
    user: observer
    credential_ref: lab_ro
    trust_store_ref: lab_hosts
```

Do not put a private key, password, known-hosts content or a per-student secret in assessment YAML, process arguments, plan files or evidence. Provision disposable fixture credentials only in the isolated lab.
