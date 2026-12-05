"""A run the user approved executes the code they were shown, or nothing."""

from __future__ import annotations

import hashlib
import json
from pathlib import Path

import pytest

from ml.trainer import ModelTrainer
from runtime.event_bridge import Worker
from tests.test_custom_estimator import ROW, custom_config, predict_cli, write_estimator

STRATEGY = """
from apex_sdk import Strategy


class S(Strategy):
    def on_init(self, params):
        self.log("{word}")

    def on_bar(self, symbol, bar):
        pass
"""


def digest(path: Path) -> str:
    return hashlib.sha256(path.read_bytes()).hexdigest()


def marking(tmp_path: Path, source: Path) -> tuple[str, Path]:
    """The file with a line that leaves a trace whenever it is imported."""
    mark = tmp_path / "imported.txt"
    return source.read_text() + f"\nopen({str(mark)!r}, 'a').write('x')\n", mark


def test_a_strategy_runs_the_source_it_is_given_not_the_file(tmp_path):
    path = tmp_path / "s.py"
    path.write_text(STRATEGY.format(word="from the file"))
    request = {"op": "init", "path": str(path), "source": "\ufeff" + STRATEGY.format(word="approved")}
    assert Worker().request(request)["logs"] == ["approved"]


def test_the_trainer_runs_only_the_approved_estimator(tmp_path):
    source = write_estimator(tmp_path)
    approved = digest(source)
    text, mark = marking(tmp_path, source)
    source.write_text(text)
    with pytest.raises(ValueError, match="changed after it was approved"):
        ModelTrainer().train(custom_config(tmp_path, source, estimator_sha256=approved))
    assert not mark.exists(), "the changed file was never imported"

    result = ModelTrainer().train(custom_config(tmp_path, source, estimator_sha256=digest(source)))
    copy = result.model_path.parent / f"{result.model_path.stem}_estimator.py"
    assert copy.read_bytes() == source.read_bytes()
    assert mark.read_text() == "x", "imported once, from the approved bytes"


def trained(tmp_path: Path):
    result = ModelTrainer().train(custom_config(tmp_path, write_estimator(tmp_path)))
    model = result.model_path
    meta = json.loads(result.metadata_path.read_text())
    row = {name: ROW.get(name, 0.0) for name in meta["feature_names"]}
    return model, model.parent / meta["estimator_copy"], ["--features-json", json.dumps(row)]


def test_the_predictor_loads_a_custom_model_only_as_approved(tmp_path):
    model, copy, row = trained(tmp_path)
    pins = ["--pin-model-sha256", digest(model), "--pin-estimator-sha256", digest(copy)]
    good = predict_cli(model, *row, *pins)
    assert good.returncode == 0, good.stderr

    refused = predict_cli(model, *row, "--refuse-custom-code")
    assert refused.returncode != 0 and "needs the user's approval" in refused.stderr

    text, mark = marking(tmp_path, copy)
    copy.write_text(text)
    changed = predict_cli(model, *row, *pins)
    assert changed.returncode != 0 and "changed after it was approved" in changed.stderr
    assert not mark.exists()

    current = ["--pin-model-sha256", "0" * 64, "--pin-estimator-sha256", digest(copy)]
    other_artifact = predict_cli(model, *row, *current)
    assert other_artifact.returncode != 0 and not mark.exists(), "nothing runs for another artifact"

    no_code = predict_cli(model, *row, "--pin-model-sha256", digest(model))
    assert no_code.returncode != 0 and not mark.exists()
