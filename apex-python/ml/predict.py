"""Inference for a trained APEX model.

Loads a ``.joblib`` artifact persisted by :mod:`ml.trainer` and scores feature rows supplied as
JSON. Prints a single JSON line.

Single row (``--features-json``):

    {"signal": <int>, "probability": <float>, "model_id": <str>, "features_used": [...]}

Many rows in one call (``--features-matrix-json``, a JSON array of rows in metadata feature order):

    {"signals": [<int>...], "probabilities": [<float|null>...], "model_id": <str>, "features_used": [...]}

Used by the Rust automation engine — the model's joblib file lives next to a
companion ``<model_id>.json`` metadata file describing feature ordering.
"""

from __future__ import annotations

import argparse
import io
import json
import sys
from dataclasses import dataclass
from pathlib import Path

import joblib

from ml.estimators import estimator_module_name, file_sha256, import_estimator_file

CHANGED = "this model changed after it was approved; nothing was run"


@dataclass
class Pins:
    """What a run is allowed to load.

    ``refuse_custom_code`` is for a caller with no approval: a model that carries its own estimator
    file is not loaded. The two hashes are for an approved run: the artifact and the estimator copy
    must be exactly the ones the user was shown.
    """

    refuse_custom_code: bool = False
    model_sha256: str | None = None
    estimator_sha256: str | None = None


def _parse_args() -> argparse.Namespace:
    parser = argparse.ArgumentParser(description="Predict with an APEX model")
    parser.add_argument("--model-path", required=True)
    group = parser.add_mutually_exclusive_group(required=True)
    group.add_argument(
        "--features-json",
        help="JSON object mapping feature name -> value, or a JSON array in metadata feature order",
    )
    group.add_argument(
        "--features-matrix-json",
        help="JSON array of rows, each a list of values in metadata feature order (batch mode)",
    )
    parser.add_argument("--refuse-custom-code", action="store_true", help="do not load a model with its own estimator file")
    parser.add_argument("--pin-model-sha256", help="load only the artifact with this hash")
    parser.add_argument("--pin-estimator-sha256", help="run only the estimator copy with this hash")
    return parser.parse_args()


def _load_model(model_path: Path, meta: dict, pins: Pins | None = None):
    """Load the joblib artifact, first making a custom estimator's code importable.

    A model trained with a custom estimator pickles instances of classes defined in the user's
    file. The copy saved next to the model is imported by file location under the module name
    the pickle refers to, so it resolves even if the original file was edited or deleted.
    """
    pins = pins or Pins()
    copy = meta.get("estimator_copy")
    approved = pins.model_sha256 is not None
    if copy and pins.refuse_custom_code:
        raise PermissionError("this model runs its own Python, which needs the user's approval")
    if approved and bool(copy) != (pins.estimator_sha256 is not None):
        raise PermissionError(CHANGED)
    if copy:
        copy_path = model_path.parent / str(copy)
        if Path(str(copy)).name != str(copy) or not copy_path.is_file():
            raise FileNotFoundError(f"this model's estimator file is missing: {copy}")
        source = None
        if approved:
            source = copy_path.read_bytes()
            if file_sha256(source) != pins.estimator_sha256:
                raise PermissionError(CHANGED)
        sys.path.insert(0, str(model_path.parent))
        module_name = meta.get("estimator_module") or estimator_module_name(str(meta.get("estimator_sha256") or ""))
    if not approved:
        if copy:
            import_estimator_file(copy_path, module_name)
        return joblib.load(model_path)
    # The artifact is a pickle: check the very bytes that are unpickled, before anything runs.
    artifact = model_path.read_bytes()
    if file_sha256(artifact) != pins.model_sha256:
        raise PermissionError(CHANGED)
    if copy:
        import_estimator_file(copy_path, module_name, source=source)
    return joblib.load(io.BytesIO(artifact))


def _probabilities(model, rows) -> list[float | None]:
    """Probability of the predicted class for each row, or None when unavailable."""
    if not hasattr(model, "predict_proba"):
        return [None] * len(rows)
    try:
        return [float(max(p)) for p in model.predict_proba(rows)]
    except Exception:
        return [None] * len(rows)


def _pins(args: argparse.Namespace) -> Pins:
    return Pins(args.refuse_custom_code, args.pin_model_sha256, args.pin_estimator_sha256)


def _predict_batch(model, model_path: Path, feature_order: list[str], raw_matrix: str) -> int:
    matrix = json.loads(raw_matrix)
    if not isinstance(matrix, list) or not all(isinstance(r, list) for r in matrix):
        print(json.dumps({"error": "features matrix must be an array of rows"}))
        return 1
    width = len(feature_order)
    if width and any(len(r) != width for r in matrix):
        print(json.dumps({"error": f"every row needs {width} values (feature order: {', '.join(feature_order)})"}))
        return 1
    rows = [[float(v) for v in r] for r in matrix]
    if not rows:
        signals, probabilities = [], []
    else:
        signals = [int(p) for p in model.predict(rows)]
        probabilities = _probabilities(model, rows)
    print(
        json.dumps(
            {
                "signals": signals,
                "probabilities": probabilities,
                "model_id": model_path.stem,
                "features_used": feature_order,
            }
        )
    )
    return 0


def main() -> int:
    args = _parse_args()
    model_path = Path(args.model_path)
    metadata_path = model_path.with_suffix(".json")

    feature_order: list[str] = []
    meta: dict = {}
    if metadata_path.exists():
        meta = json.loads(metadata_path.read_text())
        feature_order = list(meta.get("feature_names") or [])

    if args.features_matrix_json is not None:
        return _predict_batch(_load_model(model_path, meta, _pins(args)), model_path, feature_order, args.features_matrix_json)

    raw = json.loads(args.features_json)
    if isinstance(raw, dict):
        if not feature_order:
            feature_order = sorted(raw)
        try:
            row = [[float(raw[name]) for name in feature_order]]
        except KeyError as exc:
            missing = ", ".join(sorted(set(feature_order) - set(raw)))
            print(json.dumps({"error": f"missing features: {missing} (offending: {exc})"}))
            return 1
    else:
        row = [[float(v) for v in raw]]

    model = _load_model(model_path, meta, _pins(args))
    pred = model.predict(row)[0]

    probability = _probabilities(model, row)[0]

    print(
        json.dumps(
            {
                "signal": int(pred),
                "probability": probability,
                "model_id": model_path.stem,
                "features_used": feature_order,
            }
        )
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
