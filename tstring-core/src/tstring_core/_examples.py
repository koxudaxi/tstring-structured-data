from __future__ import annotations

import subprocess
import sys
from pathlib import Path

from ._conformance import _repo_root

EXAMPLE_FORMATS = ("json", "toml", "yaml")


def example_scripts(format_name: str) -> tuple[Path, ...]:
    """Return the scripts in ``examples/`` that the given backend's tests run.

    Each example names its backend with a ``<format>_`` prefix; files that start
    with ``_`` are shared helpers. Any other name would run in no backend's
    tests, so it is an error, and so is a backend without examples: its tests
    would collect nothing and pass.
    """
    if format_name not in EXAMPLE_FORMATS:
        raise ValueError(f"Unknown example format {format_name!r}.")
    examples = _repo_root() / "examples"
    if not examples.is_dir():
        raise FileNotFoundError(f"No examples directory at {examples}.")
    scripts = sorted(examples.glob("*.py"))
    unowned = [
        script.name
        for script in scripts
        if not script.name.startswith("_")
        and script.name.partition("_")[0] not in EXAMPLE_FORMATS
    ]
    if unowned:
        prefixes = ", ".join(f"{name}_" for name in EXAMPLE_FORMATS)
        raise ValueError(
            f"Examples {unowned} must start with one of {prefixes} "
            "so that a backend's tests run them."
        )
    owned = tuple(
        script for script in scripts if script.name.startswith(f"{format_name}_")
    )
    if not owned:
        raise ValueError(f"No {format_name}_*.py example in {examples}.")
    return owned


def run_example(script: Path) -> subprocess.CompletedProcess[str]:
    """Run an example script the way its README does, with this interpreter."""
    return subprocess.run(
        [sys.executable, str(script)],
        capture_output=True,
        text=True,
        check=False,
    )
