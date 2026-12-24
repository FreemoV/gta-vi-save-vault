# Contributing

Use [Issues](https://github.com/FreemoV/gta-vi-save-vault/issues) for reproducible bugs, compatibility notes and feature ideas. Do not post proprietary binaries, private paths, real save archives, credentials, or authorization codes.

- Use pinned Rust 1.100.1, Windows x64 MSVC, and disposable synthetic save directories. Run the locked Rust tests and smoke checks described in [docs/build.md](docs/build.md).
- Test setup, explicit push and restore, local statistics, Quit, and any affected cloud conflict or after-exit path.
- Keep unknown metrics unknown. Never bypass source identity validation or modify the game binaries.
- Open a focused pull request with reproduction and test evidence. Do not include registration JSON, real account data or OAuth tokens.

The release checklist and licensing process are in [docs/build.md](docs/build.md). Distribute one verified Windows x64 executable only. Use separate synthetic test data; public Google authorization remains subject to brand verification.\n