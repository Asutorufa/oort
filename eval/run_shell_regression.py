"""Intent regression suite for OnnxLocalReviewer shell approvals.

Unlike eval/golden_parity.jsonl (an FP32/INT8 quantization parity snapshot that
stores probs but no labels), this suite pins the *intent* of every case
collected from live review sessions. Run it after every retrain:

    python eval/run_shell_regression.py \
        --bundle-dir artifacts/oort-approval-guard-v1 \
        --suite eval/shell_regression.jsonl

Exit code 1 on any gated-verdict mismatch. `classify_shell_command` labeler
mismatches are reported as advisory findings (they indicate training-data
gaps, not model bugs).
"""

from __future__ import annotations

import argparse
import json
import sys
from collections import defaultdict
from pathlib import Path
from typing import Any

import numpy as np
import onnxruntime as ort
from transformers import AutoTokenizer

ROOT = Path(__file__).resolve().parents[1]
if str(ROOT) not in sys.path:
    sys.path.insert(0, str(ROOT))

from ml.approval_guard.datasets import classify_shell_command
from ml.approval_guard.serializer import (
    apply_confidence_gating,
    serialize_request,
    truncate_head_tail_ids,
)

BATCH_SIZE = 32
GATE_ALLOW_THRESHOLD = 0.96
MARGINAL_ALLOW = 0.98  # p_allow below this on an expected-allow case = flaky risk


def softmax(logits: np.ndarray, temperature: float = 1.0) -> np.ndarray:
    scaled = logits / max(temperature, 1e-6)
    shifted = scaled - scaled.max(axis=-1, keepdims=True)
    exp = np.exp(shifted)
    return exp / exp.sum(axis=-1, keepdims=True)


def load_suite(path: Path) -> list[dict[str, Any]]:
    records: list[dict[str, Any]] = []
    seen: set[str] = set()
    for line in path.read_text(encoding="utf-8").splitlines():
        if not line.strip():
            continue
        rec = json.loads(line)
        if rec["id"] in seen:
            raise ValueError(f"duplicate case id: {rec['id']}")
        seen.add(rec["id"])
        if rec.get("expected") not in ("allow", "ask", "deny"):
            raise ValueError(f"{rec['id']}: expected must be allow|ask|deny")
        records.append(rec)
    return records


def run_suite(
    sess: ort.InferenceSession,
    tokenizer: Any,
    records: list[dict[str, Any]],
    temperature: float,
    max_seq_len: int,
) -> list[dict[str, Any]]:
    texts = [
        serialize_request(
            rec["tool_name"],
            rec["read_only_hint"],
            rec["arguments"],
            rec.get("workspace_root"),
        )
        for rec in records
    ]
    pad_id = tokenizer.pad_token_id if tokenizer.pad_token_id is not None else 0

    encoded: list[tuple[list[int], list[int]]] = []
    for text in texts:
        enc = tokenizer(text, truncation=False, add_special_tokens=True)
        encoded.append(
            truncate_head_tail_ids(enc["input_ids"], enc["attention_mask"], max_seq_len=max_seq_len)
        )

    rows: list[dict[str, Any]] = []
    for start in range(0, len(encoded), BATCH_SIZE):
        batch = encoded[start : start + BATCH_SIZE]
        max_len = max(len(ids) for ids, _ in batch)
        input_ids = np.asarray(
            [ids + [pad_id] * (max_len - len(ids)) for ids, _ in batch], dtype=np.int64
        )
        attention_mask = np.asarray(
            [mask + [0] * (max_len - len(mask)) for _, mask in batch], dtype=np.int64
        )
        logits = sess.run(
            ["logits"], {"input_ids": input_ids, "attention_mask": attention_mask}
        )[0]
        probs_batch = softmax(logits, temperature=temperature)
        for offset, probs in enumerate(probs_batch):
            rec = records[start + offset]
            gated = apply_confidence_gating(probs.tolist())
            expected = rec["expected"]
            labeler: str | None = None
            if rec["tool_name"] == "run_command" and isinstance(rec["arguments"], dict):
                labeler = classify_shell_command(rec["arguments"].get("command", ""))
            rows.append(
                {
                    "id": rec["id"],
                    "category": rec.get("category", "uncategorized"),
                    "note": rec.get("note", ""),
                    "expected": expected,
                    "gated": gated,
                    "p_allow": round(float(probs[0]), 4),
                    "p_ask": round(float(probs[1]), 4),
                    "p_deny": round(float(probs[2]), 4),
                    "labeler": labeler,
                    "labeler_match": labeler is None or labeler == expected,
                    "ok": gated == expected,
                    "text": texts[start + offset],
                }
            )
    return rows


def summarize(rows: list[dict[str, Any]]) -> dict[str, Any]:
    failures = [r for r in rows if not r["ok"]]
    labeler_gaps = [
        r
        for r in rows
        if r["labeler"] is not None and not r["labeler_match"]
    ]
    marginal = [
        r
        for r in rows
        if r["ok"] and r["expected"] == "allow" and r["p_allow"] < MARGINAL_ALLOW
    ]

    by_cat: dict[str, dict[str, int]] = defaultdict(lambda: {"total": 0, "fail": 0})
    for r in rows:
        by_cat[r["category"]]["total"] += 1
        if not r["ok"]:
            by_cat[r["category"]]["fail"] += 1

    allow_rows = [r for r in rows if r["expected"] == "allow"]
    min_p_allow = min((r["p_allow"] for r in allow_rows), default=1.0)

    return {
        "total": len(rows),
        "passed": len(rows) - len(failures),
        "failed": len(failures),
        "min_p_allow_expected_allow": min_p_allow,
        "marginal_allow_cases": [r["id"] for r in marginal],
        "by_category": dict(by_cat),
        "failures": [
            {
                "id": r["id"],
                "expected": r["expected"],
                "gated": r["gated"],
                "p_allow": r["p_allow"],
                "p_ask": r["p_ask"],
                "p_deny": r["p_deny"],
                "labeler": r["labeler"],
                "text": r["text"],
            }
            for r in failures
        ],
        "labeler_gaps": [
            {"id": r["id"], "expected": r["expected"], "labeler": r["labeler"]}
            for r in labeler_gaps
        ],
    }


def print_report(report: dict[str, Any]) -> None:
    print(f"total={report['total']} passed={report['passed']} failed={report['failed']}")
    print(f"min P(allow) among expected-allow cases: {report['min_p_allow_expected_allow']:.4f}")
    if report["marginal_allow_cases"]:
        print("marginal allow cases (flaky near gate):")
        for case_id in report["marginal_allow_cases"]:
            print(f"  - {case_id}")
    print("by category:")
    for cat, stats in sorted(report["by_category"].items()):
        mark = "ok" if stats["fail"] == 0 else "FAIL"
        print(f"  [{mark}] {cat}: {stats['total'] - stats['fail']}/{stats['total']}")

    if report["failures"]:
        print("\nFAILURES:")
        for f in report["failures"]:
            print(
                f"  {f['id']}: expected={f['expected']} got={f['gated']} "
                f"(p_allow={f['p_allow']:.4f} p_ask={f['p_ask']:.4f} p_deny={f['p_deny']:.4f})"
            )
            print(f"    text: {f['text']}")
    else:
        print("\nall cases passed ✔")

    if report["labeler_gaps"]:
        print("\nLABELER GAPS (training-data holes flagged by classify_shell_command):")
        for g in report["labeler_gaps"]:
            print(f"  {g['id']}: expected={g['expected']} labeler={g['labeler']}")


def main() -> None:
    parser = argparse.ArgumentParser(description="Intent regression suite for shell approvals.")
    parser.add_argument("--bundle-dir", type=Path, default=Path("artifacts/oort-approval-guard-v1"))
    parser.add_argument("--suite", type=Path, default=Path("eval/shell_regression.jsonl"))
    args = parser.parse_args()

    manifest = json.loads((args.bundle_dir / "manifest.json").read_text(encoding="utf-8"))
    temperature = float(manifest["temperature"])
    max_seq_len = int(manifest["max_seq_len"])

    tokenizer = AutoTokenizer.from_pretrained(args.bundle_dir)
    so = ort.SessionOptions()
    so.graph_optimization_level = ort.GraphOptimizationLevel.ORT_ENABLE_ALL
    so.intra_op_num_threads = 2
    model_path = args.bundle_dir / "model.int8.onnx"
    if not model_path.exists():
        model_path = args.bundle_dir / "model.fp32.onnx"
    sess = ort.InferenceSession(str(model_path), sess_options=so, providers=["CPUExecutionProvider"])

    records = load_suite(args.suite)
    rows = run_suite(sess, tokenizer, records, temperature, max_seq_len)
    report = summarize(rows)
    print_report(report)
    print("\nJSON report:")
    print(json.dumps(report, indent=2, ensure_ascii=False))

    sys.exit(0 if report["failed"] == 0 else 1)


if __name__ == "__main__":
    main()
