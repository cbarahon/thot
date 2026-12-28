# Deployment

See [installation and operation](ON_DEMAND.md) for requirements, updates, interrupted runs and problems.

| File | Use |
| --- | --- |
| `install.sh` | Installs, updates or removes Thot. The release publishes it as `thot-install.sh` |
| `defaults.yaml`, `platforms/` | Default settings and platforms, copied to `/etc/thot` |
| `native/` | Preparation script for Debian |
| `thot-local-agent.service` | Service that runs with the professor's account |

Installation files of the old daemon are in `retired/deploy/` and are not used.
