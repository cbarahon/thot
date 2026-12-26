# Development tooling

Tools used to develop, build and test Thot. Product crates and applications live under `crates/` and `apps/`; they must not depend on anything here. `packaging/package.sh` assembles the on-demand release, and the root Makefile runs the checks.

- `check_links.py` reports Markdown links to files that do not exist. Run it with `make check-links`. Its tests are in `test_check_links.py`.
