# VM Activity migration status

The project appears to assess a submitted appliance by importing it, measuring startup time, observing its network services, and stopping and removing it. Its current project is not migrable to the unified runner yet. The available Alpine VM module controls libvirt domains. The existing VirtualBox implementation uses a separate host service and its own lifecycle and network setup.

A replacement project needs a VirtualBox provider for the shared planner, isolated lifecycle ownership, and an endpoint for each imported appliance that the assessment environment can reach. The current timing script uses VirtualBox commands and the legacy forwarding setup. A replacement needs to measure from startup to the chosen service readiness signal, repeat the measurement, and retain the observations used by the statistics check. Host credentials and fixed ports need to become fixture configuration. The legacy project remains available through its existing path.
