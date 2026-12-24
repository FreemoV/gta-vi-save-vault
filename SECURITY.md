# Security and privacy

## What the app accesses

- For snapshots, the app reads supported save files only in the save folder you explicitly select. It writes snapshots to the vault you explicitly select, and writes to the selected save folder only during a confirmed restore.
- When requested, the Americas Launcher adapter reads bounded local metadata for folder detection and on-demand statistics. It returns only selected fields (such as matched save path, valid timestamps, and launcher-reported time) to the local UI. The metadata files are not included in the backup.
- The app stores local settings, not cloud passwords, tokens or API keys. Your official desktop cloud client manages its own login and sync; Save Vault does not contact the provider.
- The interface is served on this PC's loopback address. Do not share its launch URL or session token or try to expose it on a network. The app has no hosted statistics service or telemetry.
- Cloud-backed snapshots are ordinary ZIPs, not client-side encrypted backups. Only use a private synced folder. A ZIP can contain personal gameplay information. An integrity checksum detects change; it does not prove an untrusted ZIP is safe or genuine.
- Treat files in a shared vault as untrusted. Do not restore archives from strangers. Backup and restore checks are designed to reject malformed paths and corrupted archives; do not assume recovery is transactional across a sudden shutdown or external write. Keep a second copy of important saves, close the game and launcher before restoring, and do the first test in a disposable copy.

## Report a security issue

Use GitHub's private vulnerability reporting if **Report a vulnerability** is available on this repository's Security tab. Please include the affected version, what could happen, and reproduction steps using disposable fixtures. If private reporting is not enabled, don't include sensitive details in a public issue; ask the maintainer to enable private reporting first.

Do not upload real saves, full local paths, IPs, credentials, cloud screenshots, session URLs, or backup ZIPs to a public issue. For ordinary bugs, use the bug report form and replace personal details with placeholders.
