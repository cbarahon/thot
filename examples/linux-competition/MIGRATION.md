# Linux Competition archive migration status

This directory records the migration status of the adjacent `linux-competition.thot.tgz` project archive. The project appears to assess an imported Linux appliance by timing startup and gathering guest information via SSH, then removing the imported VM.

The archive is not migrable to the unified runner yet. It contains a VirtualBox-dependent startup script, and its SSH checks rely on the legacy appliance forwarding setup. The new Alpine sandbox can have network access, but attaching its outer network does not establish a route to the imported appliance's service. A replacement project needs a VirtualBox provider with clone-scoped lifecycle ownership, a reachable fixture endpoint, and a timing operation that retains repeated readiness measurements. Preserve the SSH-derived grading evidence when building the replacement.
