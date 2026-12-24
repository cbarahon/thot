# `libvirt/boot_capture`

[Tests reference and shared settings](../tests-reference.md) · [Implementation](../../../apps/thot-test-modules/src/libvirt/boot.rs)

Native Debian KVM operation (`thot-test-libvirt`). Use the [Debian preparation example](../../../examples/ova-screening-kvm-debian/definition/assessment.yaml).

```yaml
- id: first-entry
  test: libvirt/boot_capture
  requires: [stop-baseline]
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

Direct standalone form: `thot-test-libvirt libvirt/boot_capture --name lab --boot_capture true --time_to_capture_ms 30000 --output_dir /run/thot/outputs/attempts/manual`. Add `--boot_option N` to select a menu entry; omit it for detection only.

## Parameters

| Key | Project values | Effect |
| --- | --- | --- |
| `name` | Required text matching `^[A-Za-z0-9][A-Za-z0-9_.-]{0,40}$` | Short name of a powered-off [import](libvirt-import_ova.md) |
| `boot_capture` | Boolean, default true | Enable menu, highlight and diagnostic frame retention. False still allows OCR, last-frame and post-selection capture. |
| `boot_option` | Optional integer **1–32** | One-based visible menu position. Omit it to detect a boot system without selecting an entry. |
| `time_to_capture_ms` | Integer 0–150,000, default 60,000 | Wait after selection before taking the post-selection screenshot |
| `detection_timeout_ms` | Integer 1–150,000, default 60,000 | Menu detection window |
| `capture_interval_ms` | Integer 100–2,000, default 400 | Sampling interval |
| `diagnostic_frame_count` | Integer 0–56, default 16 | Number of early samples eligible for JPEG retention. Zero disables these images. |

The [packaged contract](../../../packaging/native-tests/ova-libvirt.json) declares 56 diagnostic slots, each limited to 512 KiB. Omitted `boot_capture` defaults to true and the delay defaults to 60,000 ms. The executable rejects selections above 32 even if an older catalog advertises more.

## How selection works

Provide nested KVM, libvirt and QEMU with screenshot and key injection support, storage for private QCOW2 overlays, EFI variables where needed, and Tesseract with supported language data (`eng`, `spa`, `cat`). The standalone command receives an attempt output directory through `--output_dir`; the retained SDK compatibility path uses its ABI v2 request field. Budget wall time for startup, paused OCR, selection delay and cleanup in addition to guest running time.

Each call reaps stale attempts and cold-boots a separate domain. Screen sampling pauses the attempt for capture and OCR. Recognition looks for GRUB, ISOLINUX, SYSLINUX, Windows Boot Manager, systemd-boot, rEFInd or UEFI boot manager text. Serial output provides timing clues. If the requested entry is visible, the module sends position minus one Down keys and Enter. A saved default or submenu can change the actual selection. Compare the highlighted row with the post-selection frame.

## Evidence and failure modes

The [approved CLI](../tests-reference.md#standalone-cli-contract) supplies `--output_dir PATH` and delegates manifest collection to the agent.

Stdout is **YAML** with schema version 1. Check `status`, `reason`, `boot_system`, `menu_entries`, `selection`, `key_events`, `timing`, `frames` and `post_selection_text` where present. Attempt identity, resource counts, cleanup, stop method and `artifact_paths` document the disposable VM. Diagnostics may also appear on stderr.

- `captured` means a post-selection image was obtained. It cannot establish that the OS reached login.
- `partial` covers missing OCR or output, no detected menu, an unavailable ordinal or missing frame. No detected menu gives exit 1. Other partial outcomes can return 0. Check `selection.sent` before using a screenshot as selection evidence.
- `capture_failed`, `cleanup_failed` and `capture_and_cleanup_failed` return 1 with diagnostics. Invalid input can return 1 with empty stdout. Infrastructure errors can prevent capture entirely.

The required trace is `capture-diagnostics.json` (1 MiB maximum). Optional `menu.png`, `selected-highlight.png`, `post-selection.png` and `last-frame.png` allow 8 MiB each. Optional `diagnostic-frame-01.jpg` through `diagnostic-frame-56.jpg` allow 512 KiB each. Check the artifact list for files actually produced.
