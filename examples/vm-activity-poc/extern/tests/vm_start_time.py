#!/usr/bin/env python3
# Purpose: Measure HTTP readiness and save bounded response evidence.
"""Observe readiness of an already-started, caller-owned VM service.

VM startup and shutdown belong to separately gated lifecycle operations. This
program has no host hypervisor access and never changes VM state.
"""

import argparse
import json
import sys
import time
import urllib.error
import urllib.request
from pathlib import Path

MAX_BODY = 10 * 1024 * 1024


def observe(vm_name: str, url: str, timeout_seconds: int, output_dir: Path) -> dict:
    output_dir.mkdir(parents=True, exist_ok=True)
    response_path = output_dir / "response.bin"
    started_at = time.time()
    start = time.monotonic()
    status = None
    body = b""
    error = None
    while time.monotonic() - start < timeout_seconds:
        try:
            request = urllib.request.Request(url, headers={"User-Agent": "thot-vm-readiness/1"})
            with urllib.request.urlopen(request, timeout=min(2, timeout_seconds)) as response:
                status = response.status
                body = response.read(MAX_BODY + 1)
            break
        except urllib.error.HTTPError as response:
            status = response.code
            body = response.read(MAX_BODY + 1)
            break
        except (urllib.error.URLError, TimeoutError, OSError) as exc:
            error = str(exc)
            time.sleep(min(0.25, max(0, timeout_seconds - (time.monotonic() - start))))

    elapsed_ms = round((time.monotonic() - start) * 1000)
    if status is not None:
        response_path.write_bytes(body[:MAX_BODY])
    result = {
        "schema_version": 1,
        "status": "ready" if status is not None else "not_ready",
        "vm_name": vm_name,
        "url": url,
        "started_at_unix": started_at,
        "elapsed_ms": elapsed_ms,
        "http_status": status,
        "response_path": "response.bin" if status is not None else None,
        "response_truncated": len(body) > MAX_BODY,
        "error": error if status is None else None,
    }
    (output_dir / "readiness.json").write_text(json.dumps(result, sort_keys=True) + "\n")
    return result


def main(argv=None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--vm_name", required=True, help="opaque imported VM identity for evidence")
    parser.add_argument("--url", required=True, help="service readiness URL reachable from this guest")
    parser.add_argument("--timeout_seconds", type=int, default=120)
    parser.add_argument("--output_dir", type=Path, required=True)
    args = parser.parse_args(argv)
    if not args.vm_name.strip() or args.timeout_seconds < 1:
        parser.error("--vm_name must be nonempty and --timeout_seconds must be positive")
    try:
        result = observe(args.vm_name, args.url, args.timeout_seconds, args.output_dir)
    except OSError as exc:
        print(f"output_generation_failed: {exc}", file=sys.stderr)
        return 10
    print(json.dumps(result, sort_keys=True))
    return 0


if __name__ == "__main__":
    sys.exit(main())
