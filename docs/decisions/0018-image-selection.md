# ADR 0018: Choose the Platform Image for Each Run

**Status:** current, implemented in December 2026. It applies decision D8 of the [December 2026 architecture review](../architecture-review-2026-12.md#d8-how-should-baselines-be-supplied).

## Context

Each platform profile named one exact image. To use a newer system, somebody had to edit a file in `/etc/thot`. Preparing Alpine also downloaded a helper program, `apk.static`, and ran it on the host with the professor's account. Alpine removes old versions of that helper, so an ordinary update of its server could stop a published Thot release from preparing Alpine.

Always using the latest image has a risk of its own: two students of the same class must not be tested on different systems because a new image appeared halfway.

## Decision

1. Without an address in the configuration, a new run uses the latest official image. For Debian this is the current stable release, so it changes from 13 to 14 when Debian does.
2. `platform.image_url` selects another image. It is a normal setting, so a project can set it without administrator access. `platform.image_sha512` is optional. Without it, Thot downloads the image before the run, calculates its digest, and shows a warning with the value.
3. The image is chosen **before** the plan is saved. The plan records its address, version and digest. All the students of the run use it, and a resumed run keeps it.
4. If the image cannot be obtained from its server, Thot uses the last image it prepared for the same request and says so. If there is none, the run fails with the reason.
5. Packages are installed inside the image, with its own `apk` or `apt`. No downloaded program runs on the host.
6. The catalogue lists the packages that each internal test needs on each system, and the settings it requires. Thot adds the packages to the plan. The professor lists only the packages for external tests and scripts.

## Consequences

- A baseline depends on the content of its image, not on its address. The same image from two addresses is prepared once.
- Groups examined on different days can get different images. When they must be equal, set `image_url` and `image_sha512` in the project.
- Thot trusts the digest that Alpine and Debian publish next to the image, over HTTPS. It is the same trust that their packages already need. A fixed `image_sha512` gives a stronger check.
- If Alpine or Debian rename their images, new runs use the last prepared one until Thot is updated, or until the professor sets an address.
- Each new image adds a baseline of up to several gigabytes. `thot cache` lists them with their size and last use. Thot does not delete them.
- Alpine images are supported in both layouts: one file system without partitions, started by extlinux, and three partitions, started by Limine (Alpine 3.24.2 and later).
