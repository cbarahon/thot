# `libvirt/boot_capture`

[Tests reference and shared settings](../tests-reference.md) · [Implementation](../../../apps/thot-test-modules/src/libvirt/boot.rs)

Native Debian KVM operation (`thot-test-libvirt`). Use the [Debian preparation example](../../../examples/ova-screening-kvm-debian/definition/assessment.yaml).

```yaml
- id: first-entry
  test: libvirt/boot_capture
  requires: [import]
  parameters:
    name: lab
    boot_capture: true
    boot_option: 1
    time_to_capture_ms: 30000
    detection_timeout_ms: 60000
    capture_interval_ms: 400
    diagnostic_frame_count: 4
  timeout_seconds: 600
```

## Parameters

| Key | Project values | Effect |
| --- | --- | --- |
| `name` | Required text matching `^[A-Za-z0-9][A-Za-z0-9_.-]{0,40}$` | Short name of a powered-off [import](libvirt-import_ova.md) |
| `boot_capture` | Required Boolean | Enable menu, highlight and diagnostic frame retention. False still allows OCR, last-frame and post-selection capture. |
| `boot_option` | Required integer **1–32** | One-based visible menu position. The catalog permits up to 256 but the module rejects positions above 32. |
| `time_to_capture_ms` | Required integer 0–150,000 | Wait after selection before taking the post-selection screenshot |
| `detection_timeout_ms` | Integer 1–150,000, default 60,000 | Menu detection window |
| `capture_interval_ms` | Integer 100–2,000, default 400 | Sampling interval |
| `diagnostic_frame_count` | Integer 0–16, default 16 | Number of early samples eligible for JPEG retention. Zero disables these images. |

The [packaged contract](../../../packaging/native-tests/ova-libvirt.json) declares 16 diagnostic slots. The executable alone accepts up to 56 and defaults omitted `boot_capture` to true and delay to 60,000 ms. Omitting `boot_option` in a direct request enables detection alone (`boot_system_detected`).

## How selection works

Provide nested KVM, libvirt and QEMU with screenshot and key injection support, storage for private QCOW2 overlays, EFI variables where needed, and Tesseract with supported language data (`eng`, `spa`, `cat`). ABI v2 supplies an attempt output directory. Budget wall time for startup, paused OCR, selection delay and cleanup in addition to guest running time.

Each call reaps stale attempts and cold-boots a separate domain. Screen sampling pauses the attempt for capture and OCR. Recognition looks for GRUB, ISOLINUX, SYSLINUX, Windows Boot Manager, systemd-boot, rEFInd or UEFI boot manager text. Serial output provides timing clues. If the requested entry is visible, the module sends position minus one Down keys and Enter. A saved default or submenu can change the actual selection. Compare the highlighted row with the post-selection frame.

## Evidence and failure modes

The [approved CLI](../tests-reference.md#standalone-cli-contract) supplies `--output_dir PATH` and delegates manifest collection to the agent. The current module uses the SDK output context described here.

Stdout is **YAML** with schema version 1. Check `status`, `reason`, `boot_system`, `menu_entries`, `selection`, `key_events`, `timing`, `frames` and `post_selection_text` where present. Attempt identity, resource counts, cleanup, stop method and `artifact_paths` document the disposable VM. Diagnostics may also appear on stderr.

- `captured` means a post-selection image was obtained. It cannot establish that the OS reached login.
- `partial` covers missing OCR or output, no detected menu, an unavailable ordinal or missing frame. No detected menu gives exit 1. Other partial outcomes can return 0. Check `selection.sent` before using a screenshot as selection evidence.
- `capture_failed`, `cleanup_failed` and `capture_and_cleanup_failed` return 1 with diagnostics. Invalid input can return 1 with empty stdout. Infrastructure errors can prevent capture entirely.

The required trace is `capture-diagnostics.json` (1 MiB maximum). Optional `menu.png`, `selected-highlight.png`, `post-selection.png` and `last-frame.png` allow 8 MiB each. Optional `diagnostic-frame-01.jpg` through `diagnostic-frame-16.jpg` allow 512 KiB each. Check the artifact list for files actually produced.
