# Deployment

Use [on-demand installation and operation](ON_DEMAND.md) for the migrated product.

`install.sh` installs the complete verified release and systemd user unit. `thot run` starts the ordinary account's supervisor on demand. No root daemon, VirtualBox service, legacy configuration, environment override or shared host VM directory is required. Existing data and accounts survive installation and uninstall.

Build a local release with `packaging/package.sh`, then install it with:

```sh
sudo bash deploy/install.sh --archive /absolute/path/to/dist/thot-linux-x86_64-unknown-linux-gnu.tar.gz
```

Keep the generated sibling `SHA256SUMS` with the archive. Stop retired services after finishing old work before installing. Historical deployment files are retained under `retired/deploy/` and are not part of the on-demand release.
