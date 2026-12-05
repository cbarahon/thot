# Operation migration inventory

The published parameter, output and capability declarations are linked per row. All rows remain open for combined-runtime qualification. The listed scenarios are acceptance fixtures.

| Operation | Manifest | Parameters | Prior selector | Fixture and expected evidence |
|---|---|---|---|---|
| `libguestfs/disk_info` | [disk](../../packaging/native-tests/disk.json) | disk_path, disk_name | None | Projected disk image yields structured inspection data |
| `libguestfs/linux_rootfs_info` | [disk](../../packaging/native-tests/disk.json) | disk_path, disk_name | None | Projected disk image yields structured inspection data |
| `libguestfs/linux_tinycore_info` | [disk](../../packaging/native-tests/disk.json) | disk_path, disk_name | None | Projected disk image yields structured inspection data |
| `libvirt/import_ova` | [libvirt](../../packaging/native-tests/libvirt.json) | ova, name, max_vcpus, max_memory_mib | None | Nested VM lifecycle records the requested operation and outcome |
| `libvirt/start_vm` | [libvirt](../../packaging/native-tests/libvirt.json) | name | None | Nested VM lifecycle records the requested operation and outcome |
| `libvirt/stop_vm` | [libvirt](../../packaging/native-tests/libvirt.json) | name | None | Nested VM lifecycle records the requested operation and outcome |
| `libvirt/destroy_vm` | [libvirt](../../packaging/native-tests/libvirt.json) | name | None | Nested VM lifecycle records the requested operation and outcome |
| `network/nmap` | [network](../../packaging/native-tests/network.json) | host, ports, top_ports, exclude-ports | None | Authorized fixture service yields structured scan observations |
| `test/output_fixture` | [output-fixture](../../packaging/native-tests/output-fixture.json) | size_bytes | None | Requested bytes produce a verified fixture artifact |
| `ssh/get_host_info` | [ssh](../../packaging/native-tests/ssh.json) | host, port, user, pass | None | Authorized fixture service yields host information |
| `stats/regex_extract` | [stats](../../packaging/native-tests/stats.json) | tests, property, data_type, regex | tests | Prior stdout fixtures produce extracted values or selected rows |
| `stats/yaml_extract` | [stats](../../packaging/native-tests/stats.json) | tests, property, data_type, JSONPath | tests | Prior stdout fixtures produce extracted values or selected rows |
| `aggr/select` | [stats](../../packaging/native-tests/stats.json) | tests, property, condition, value | tests | Prior stdout fixtures produce extracted values or selected rows |
| `aggr/join` | [stats](../../packaging/native-tests/stats.json) | tests, filter_property, filter_condition, filter_value | tests | Prior stdout fixtures produce extracted values or selected rows |

## Legacy consumers

- OVA screening uses the four canonical libvirt operations. VM Activity and the Linux Competition archive use the four VirtualBox lifecycle operations. Qualify import metadata, boot and timeout behavior and cleanup on a disposable VM before removing the old adapter.
- VM Activity uses Nmap, SSH and YAML extraction. The archive uses SSH. Both reference `extern/tests/vm_start_time.py`; the archive contains its implementation. Port its repeated VM startup timing and preserve elapsed-time observations and the separate grade checks.
- The Alpine sum project uses `check-syntax.sh`, `check-sum.sh` and the POSIX sum module. Qualify syntax, exact stdout and exit status using the three shipped submissions. Preparation scripts are provider setup.
- Engine `import/csv` takes an instructor CSV and produces typed rows without prior results. The packaged stats module exposes it without a prior selector. For final qualification, use an initial test with `filepath: fixtures/observations.csv` and `external_id: $.student.external_id`. The instructor file is projected read-only by virtiofs. The fixture has exit codes 0 and 2.
- The engine also accepts instructor-owned `extern/*` paths. Verify sealed paths, argument mapping, stdout, stderr and exit status. Grade via project checks. Aggregation operations return observations for later consumers. Similarly named rubric checks evaluate evidence and do not launch modules.

## Native VirtualBox

The separate `thot-test-virtualbox` module provides `VirtualBox/import_ova`, `VirtualBox/start_vm`, `VirtualBox/stop_vm` and `VirtualBox/destroy_vm`. Platform preparation must install VBoxManage on the guest PATH and configure VirtualBox for the task user. The module derives a VM name from the run, unit and logical VM name. It returns VBoxManage exit status and streams as observations. [VirtualBox operation declarations](../../packaging/native-tests/virtualbox.json)

Qualification still needs an appliance lifecycle run on a compatible platform, including cancellation and cleanup. The legacy service also provides import metadata filtering, network forwarding and storage configuration. Compare those features with the requirements of VM Activity and Linux Competition before retiring that service.
