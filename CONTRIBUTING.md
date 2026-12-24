# Contributing

Use [Issues](https://github.com/FreemoV/gta-vi-save-vault/issues) for reproducible bugs, compatibility notes and feature ideas. If you're reporting a new save format, list the candidate filename pattern or extension and what you observed. Don't post proprietary binaries, private paths, or real save archives.

1. Make a separate temporary directory for synthetic save files and another one for the vault.
2. Use Python 3.10 or newer. Run `python -m unittest discover -s tests -v`.
3. Check initial setup, manual backup, an explicit restore of a disposable file, local statistics, and Quit. For Windows-only behavior, test on Windows and report the version.
4. Open a focused pull request that describes the behavior and tests. New integrations must not scrape credentials, launch an unknown binary, claim cloud upload success without verifying it, or enable background behavior by default.

## Maintainer release checklist

- Check native Windows setup, the after-exit watcher, and end-to-end backup/restore on disposable saves.
- Verify that only intended sources enter the distribution. Check the ZIP and its SHA-256, then extract it and launch that copy.
- The **Package Windows builds** workflow runs on main or on request. It smoke-tests the extracted source and standalone x64 ZIPs and uploads them and their SHA-256 checksums as Actions artifacts. A `v*` tag also creates a draft prerelease with the same assets; publish it only after review.
- Keep README compatibility and limitations current. Don't claim a tested cloud transfer until upload and subsequent download have actually been verified.

The Windows executable is built with [PyInstaller 6.22.3](https://pypi.org/project/pyinstaller/6.22.3/) and CPython 3.14.11 x64. All build wheels are hash-pinned in `scripts/windows-build-requirements.txt`. The ZIP includes the runtime license and build dependency notices. The source distribution does not need or install any of these build packages.
