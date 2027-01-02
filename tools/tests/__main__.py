"""Run the tests of the Python tools without pytest.

    python3 -m tools.tests

Each test is a function named test_* in a module named test_*.py. A test
fails when it raises. pytest runs the same files.
"""
from __future__ import annotations

import importlib
import pathlib
import sys
import traceback


def main() -> int:
    failed = count = 0
    for path in sorted(pathlib.Path(__file__).parent.glob("test_*.py")):
        module = importlib.import_module(f"tools.tests.{path.stem}")
        for name in sorted(n for n in vars(module) if n.startswith("test_")):
            count += 1
            try:
                getattr(module, name)()
            except Exception:  # a failed test must not stop the others
                failed += 1
                print(f"FAILED {path.stem}.{name}", file=sys.stderr)
                traceback.print_exc()
    print(f"tools tests: {count - failed} of {count} passed")
    return 1 if failed else 0


if __name__ == "__main__":
    raise SystemExit(main())
