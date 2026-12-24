"""Portable launcher for Vice City Save Vault."""
import sys
from pathlib import Path


def main():
    if sys.version_info < (3, 10):
        print("Save Vault requires Python 3.10 or later.", file=sys.stderr)
        return 2
    from vault.app import main as run

    if getattr(sys, "frozen", False):
        web = Path(sys._MEIPASS) / "web"
    else:
        web = Path(__file__).resolve().parent / "web"
    return run(web)


if __name__ == "__main__":
    raise SystemExit(main())
