from __future__ import annotations

from pathlib import Path

import pytest
from tstring_core._examples import example_scripts, run_example


@pytest.mark.parametrize("script", example_scripts("json"), ids=lambda path: path.name)
def test_json_example_runs(script: Path) -> None:
    completed = run_example(script)

    assert completed.returncode == 0, completed.stderr
    assert completed.stdout
