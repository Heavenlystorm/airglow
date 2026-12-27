# Verifying the managed lighting service

Changing a channel length writes to the OpenRGB server's profile. Airglow only offers that operation on its own verified service. Discovery and normal configured lighting routes still work with an external server. If ownership cannot be confirmed, use the zone editor on the server and then rescan in Airglow.

The worker inspects the actual connected IPv4 loopback endpoints. It requires the server at `127.0.0.1:6742` and the matching accepted socket, including the client's ephemeral port. The initial result describes the editor's availability. A confirmed change must verify ownership on the same connection at the start of setup and immediately before the modifying request. The [zone protocol](OPENRGB_ZONE_PROTOCOL.md) also checks controller identity, layout and readback.

## Windows

1. The accepted TCP row must match a single server PID. Airglow checks the executable path, the manifest's backend directory, component pin and endpoint, and the process creation time.
2. The launcher and the installer's direct-start fallback run the adjacent OpenRGB executable with the private profile. They publish an administrative receipt for the child PID and creation time. A new, exclusively created temporary file gets a protected access control list before any bytes are written. After the write is flushed, the launcher replaces the previous directory entry. Publication failure leaves the service available for regular use.
3. Before trusting a receipt, the desktop client inspects both `OpenRGBProfile` and `OpenRGBProfile/OpenRGB`. The owner must be SYSTEM or Administrators, the access control list must be protected against inheritance, and Users may have at most read and execute access. The same policy applies to the receipt's open handle. The settings file must exist. `Configuration.json` can be absent until the first save. Redirected paths or hard-linked files fail verification. These checks do not repair permissions or create files.
4. New installations mark `openrgb_session_required` in the backend manifest. A missing, malformed, redirected, unprotected or stale receipt cannot authorize a change. A sensors-only repair preserves a receipt requirement.
5. A missing receipt permits an independent command-line check only for an older managed launcher recorded in the manifest. The supported Windows helper tags are `v3.4.0-beta.1`, `v3.4.0-beta.2`, `v3.4.0` and `v3.4.1`. Their launcher source used the private profile before receipts were introduced. The exact executable, flags, argument count and private profile must match. A failure to read an elevated command line leaves setup unavailable. Both paths check the accepted socket PID again.

### Recovering after a failed upgrade

If setup starts a new lighting service but later rolls back to an older launcher, a receipt from the interrupted run can remain. An older launcher cannot refresh it. Airglow then leaves channel sizing unavailable even after a restart. Complete a full repair with the matching installer and hardware setup enabled, then rescan. A sensors-only repair cannot refresh the lighting receipt. Keep the receipt and profile permissions intact.

### Upgrading only the sensors

A sensors-only repair records the new installer in `helper_version`. If it keeps a supported older launcher, setup separately records that launcher's original helper in `legacy_openrgb_helper_version`. This requires the same backend directory, OpenRGB component, server address and managed task. The task must point directly to the existing Airglow launcher in the private OpenRGB folder. A missing launcher, a redirected path or a task that runs OpenRGB directly fails this check.

The original version survives subsequent sensors-only repairs. The receipt requirement always takes precedence. An unknown recorded launcher version disables the legacy check. Reinstalling OpenRGB clears the exception and requires a receipt, even if the packaged OpenRGB version stayed the same. If ownership remains unavailable, use **Repair full install** to install the current launcher.

## Linux

The process must be the child Airglow started. The verifier checks the installed executable, the working directory and the ownership and permissions of the private configuration paths. It matches the accepted socket inode in the current network namespace against that child's file descriptors. A missing child, unreadable process metadata or redirected profile disables in-app sizing.

## Offline verification

Run these checks on Windows in the repository root.

```powershell
$env:AIRGLOW_NO_HARDWARE = '1'
cargo test --locked --offline -j 1 -p airglow-setup --lib install::tests::sensors_only_upgrade -- --test-threads=1
cargo test --locked --offline -j 1 -p airglow-setup --lib -- managed_socket::tests::matches_the_accepted_socket_including_both_ports managed_socket::tests::missing_receipts managed_socket::tests::protected_record managed_socket::tests::unprotected_profile openrgb::tests::profile_and_receipt_permissions openrgb::server::session_publication manifest::tests::receipt_policy --test-threads=1
cargo test --locked --offline -j 1 -p airglow-core --lib owned_bridge:: -- --test-threads=1
```

Both platforms run the test executable as an isolated child listening on an ephemeral IPv4 loopback port. The tests check the accepted socket, reject a reversed connection and exercise closing and reconnecting. Windows tests cover the process generation and security descriptors. Linux checks temporary profile ownership and redirected files. They do not launch the service, exercise an elevated sign-in task, change the installed profile or test physical devices. A verified receipt establishes a launch identity. Confirming persistence on a specific machine still requires checking the channel after a managed service restart.
