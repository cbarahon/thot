# ADR 0005: Single Developer OAuth Desktop Client with `drive.readonly`

## Context

Professors store student deliverables in their own Google Drive folders. Requiring every professor to create a Google Cloud project is impractical, while using Google's `drive.file` scope (with Picker) does not establish automatic access to future child files uploaded into a folder and permits file modification. Google's device-code flow does not support `drive.readonly`.

## Decision

1. Bundle one developer-registered Google Cloud OAuth **Desktop app** client in Thot releases (overridable via `THOT_GDRIVE_CLIENT_ID` / `THOT_GDRIVE_CLIENT_SECRET`), while each professor independently authorizes and caches their own tokens in `~/.config/thot/google-drive-token.json` (`0600`).
2. Request the `https://www.googleapis.com/auth/drive.readonly` scope using a localhost loopback callback (with manual SSH port-forwarding instructions for headless hosts).

## Consequences

- **Positive**: Professors do not manage Google Cloud projects, Drive access is strictly read-only, and direct folder listing works automatically for existing and newly submitted files.
- **Negative**: `drive.readonly` grants read access across all files visible to the consenting account; External Testing mode enforces 7-day refresh token expiry and developer-managed test users; production publishing requires Google restricted-scope verification; headless hosts require an SSH tunnel or manual token-cache transfer.
