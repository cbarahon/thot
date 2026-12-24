# Development tooling

This directory is reserved for tools and automation used to develop, build and test Thot. Product crates and applications live under `crates/` and `apps/`; they must not depend on tooling here. The on-demand release is assembled by `packaging/package.sh` and validated by the root Makefile targets.
