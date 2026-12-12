# `thotd` engine service

`thotd` validates projects, schedules submissions, stores normalized test results, and calculates grades. VirtualBox tests are submitted to the separate `thot-virtualbox-agent` HTTP service; that service connects to the configured host over SSH and runs `VBoxManage`. See [`deploy/README.md`](../../deploy/README.md) and [`apps/thot-virtualbox-agent/README.md`](../thot-virtualbox-agent/README.md) for setup. The CLI uses the daemon API and never invokes `VBoxManage` itself.

## Project and run files

The canonical project configuration is `configuration.thot.yaml`; legacy `configuration.yaml` is accepted when the canonical file is absent, and a project containing both is rejected. Roster input is `students.csv` or `students.yaml`; assignment input is `assignments.yaml` or `assignments.json`. Projects may be directories or supported `.thot` archives. Paths to packaged scripts and CSV inputs resolve inside the project snapshot.

A directory project stores new runs under `results/run_<YYYY-MM-DD-HH-MM-SS>/`; archive projects use `/var/lib/thot/artifacts/projects/<project-id>/results/<run-id>/`. A run contains `run.yaml`, `snapshot/project/`, and one directory per student. Each student directory contains `expedient.yaml` and one directory per test, with stdout, stderr, normalized result, and any evidence files directly inside the test directory. Older runs under `runs/` remain readable and maintainable. The engine writes expedients; an agent may write only to its assigned test folder. Agent tasks/results use the versioned protocol in `thot-core::agent_protocol`; HTTP routes are `/v1/capabilities` and `/v1/tasks`.

SQLite remains the service's index for run, roster, assignment, and delivery lookups. Project files and run result files provide the portable inputs and evidence. The API currently supports one active run at a time.

## Runtime configuration and trust

The daemon defaults to `127.0.0.1:8081` and `/var/lib/thot/thot.sqlite3`. `THOT_VBOX_AGENT_URL` selects the agent and `THOT_VBOX_AGENT_TOKEN` supplies its optional bearer token. `THOTD_ARTIFACT_ROOT`, `THOTD_STORAGE_ROOT`, timeouts, output limits, and guest firewall confirmation are configured in `/etc/thot/thotd.env`.

External tests are trusted instructor programs and run with daemon-account permissions. VirtualBox guest access still requires host firewall and guest egress controls. Built-in VirtualBox tests use the remote agent, while existing orphan-VM maintenance commands still use the daemon's local `VBoxManage` settings.

## API routes

- `GET /health`
- `POST /import/students`, `GET /get/students`
- `POST /api/v1/runs`, `GET /api/v1/runs/{run_id}`, `POST /api/v1/runs/{run_id}/cancel`
- `GET /api/v1/expedients/{expedient_id}`, `POST /api/v1/expedients/{expedient_id}/cleanup`
- `GET /api/v1/reports/runs`
- `GET /api/v1/reports/deliveries?run_id=...&view=summary|tests|checks`


## Native KVM sandbox API

`thotd` can launch the same native `SandboxProject` workflow as `thot run` through `POST /api/v1/sandbox/runs`; poll `GET /api/v1/sandbox/runs/{run_id}` for state and results. The daemon serves report projections (`instructor`, `student`, `export`) and verified content-addressed artifacts. See [the native daemon run contract](../../docs/architecture/native-daemon-runs.md) for request shape, status/failure semantics, agent configuration and storage permissions. Set `THOT_ALPINE_AGENT` if the installed agent is not at `/usr/local/bin/thot-alpine-agent`. The daemon service account must have KVM/libvirt access and writable access to the configured native runtime storage.
