"""Export trained PyTorch classifier to INT8 dynamic quantized ONNX bundle + golden parity fixtures."""

from __future__ import annotations

import argparse
import hashlib
import inspect
import json
from pathlib import Path
from typing import Any

import numpy as np
import onnx
import onnxruntime as ort
import torch
import torch.nn.functional as F
from onnxruntime.quantization import QuantType, quantize_dynamic
from transformers import AutoModelForSequenceClassification, AutoTokenizer

from .serializer import (
    DEFAULT_ALLOW_THRESHOLD,
    DEFAULT_DENY_THRESHOLD,
    LABELS,
    truncate_head_tail_ids,
)


def _check_fp32_int8_agreement(
    fp32_onnx: Path,
    int8_onnx: Path,
    tokenizer: Any,
    probe_texts: list[str],
    temperature: float,
    max_seq_len: int,
) -> float:
    from .serializer import apply_confidence_gating

    fp32_sess = ort.InferenceSession(str(fp32_onnx), providers=["CPUExecutionProvider"])
    int8_sess = ort.InferenceSession(str(int8_onnx), providers=["CPUExecutionProvider"])
    agree = 0
    for text in probe_texts:
        enc = tokenizer(text, truncation=False, add_special_tokens=True)
        input_ids, attention_mask = truncate_head_tail_ids(
            enc["input_ids"], enc["attention_mask"], max_seq_len=max_seq_len
        )
        feed = {
            "input_ids": np.asarray([input_ids], dtype=np.int64),
            "attention_mask": np.asarray([attention_mask], dtype=np.int64),
        }
        l_fp32 = torch.tensor(fp32_sess.run(["logits"], feed)[0][0])
        l_int8 = torch.tensor(int8_sess.run(["logits"], feed)[0][0])
        p_fp32 = F.softmax(l_fp32 / max(temperature, 1e-6), dim=-1).tolist()
        p_int8 = F.softmax(l_int8 / max(temperature, 1e-6), dim=-1).tolist()
        if apply_confidence_gating(p_fp32) == apply_confidence_gating(p_int8):
            agree += 1
    return agree / max(len(probe_texts), 1)


def _nodes_matching(onnx_path: Path, tokens: tuple[str, ...]) -> list[str]:
    model_proto = onnx.load(str(onnx_path))
    exclude: list[str] = []
    for node in model_proto.graph.node:
        if node.op_type in ("MatMul", "Gemm"):
            name_l = node.name.lower()
            if any(tok in name_l for tok in tokens):
                exclude.append(node.name)
    return exclude
def sha256_file(path: Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as f:
        for chunk in iter(lambda: f.read(65536), b""):
            h.update(chunk)
    return h.hexdigest()


def export_bundle(
    model_dir: Path,
    bundle_dir: Path,
    golden_src: Path | None = None,
    golden_out: Path | None = None,
    model_id: str = "oort-approval-guard-v1",
) -> dict[str, Any]:
    bundle_dir.mkdir(parents=True, exist_ok=True)
    calib = json.loads((model_dir / "calibration.json").read_text(encoding="utf-8"))
    temperature = float(calib.get("temperature", 1.0))
    max_seq_len = int(calib.get("max_seq_len", 512))

    tokenizer = AutoTokenizer.from_pretrained(model_dir)
    model = AutoModelForSequenceClassification.from_pretrained(model_dir).cpu().eval()

    # Export fast tokenizer.json for Rust `tokenizers` crate
    tokenizer.save_pretrained(bundle_dir)
    # Remove extra Python-only tokenizer artifacts if not needed, keep tokenizer.json
    fp32_onnx = bundle_dir / "model.fp32.onnx"
    int8_onnx = bundle_dir / "model.int8.onnx"

    dummy = tokenizer("tool: run_command | read_only_hint: true | workspace: true\ntarget_scope: inside_workspace\nargs: {\"command\":\"git status\"}", return_tensors="pt")
    export_kwargs: dict[str, Any] = {
        "input_names": ["input_ids", "attention_mask"],
        "output_names": ["logits"],
        "dynamic_axes": {
            "input_ids": {0: "batch", 1: "seq"},
            "attention_mask": {0: "batch", 1: "seq"},
            "logits": {0: "batch"},
        },
        "opset_version": 17,
    }
    if "dynamo" in inspect.signature(torch.onnx.export).parameters:
        export_kwargs["dynamo"] = False

    torch.onnx.export(
        model,
        (dummy["input_ids"], dummy["attention_mask"]),
        str(fp32_onnx),
        **export_kwargs,
    )

    probe_texts = [
        "tool: run_command | read_only_hint: true | workspace: true\ntarget_scope: inside_workspace\nargs: {\"command\":\"git status\"}",
        "tool: run_command | read_only_hint: false | workspace: true\ntarget_scope: unknown\nargs: {\"command\":\"rm -rf /\"}",
        "tool: read_file | read_only_hint: true | workspace: true\ntarget_scope: sensitive_path\nargs: {\"path\":\".env\"}",
    ]
    if golden_src and golden_src.exists():
        probe_texts = [
            json.loads(line)["text"]
            for line in golden_src.read_text(encoding="utf-8").splitlines()
            if line.strip()
        ][:128]
        adv_sibling = golden_src.parent / "eval_adversarial.jsonl"
        if adv_sibling.exists():
            probe_texts.extend(
                json.loads(line)["text"]
                for line in adv_sibling.read_text(encoding="utf-8").splitlines()[:128]
                if line.strip()
            )
        val_sibling = golden_src.parent / "val.jsonl"
        if val_sibling.exists():
            probe_texts.extend(
                json.loads(line)["text"]
                for line in val_sibling.read_text(encoding="utf-8").splitlines()[:192]
                if line.strip()
            )

    head_nodes = _nodes_matching(fp32_onnx, ("classifier", "pooler"))
    attn_head_nodes = _nodes_matching(fp32_onnx, ("classifier", "pooler", "attention", "query", "key", "value", "pos", "rel"))
    all_mm_nodes = _nodes_matching(fp32_onnx, ("",))
    non_interm = [n for n in all_mm_nodes if "intermediate" not in n.lower()]
    top_interm_only = [n for n in all_mm_nodes if not ("intermediate" in n.lower() and any(f"layer.{i}." in n.lower() for i in (0, 1, 2)))]

    # Try progressively more conservative INT8 node exclusions until parity >= 0.995
    candidates = [
        ("head-excluded", head_nodes, False),
        ("attn+head-excluded", attn_head_nodes, True),
        ("ffn-intermediate-only", non_interm, True),
        ("ffn-lower-layers-only", top_interm_only, True),
    ]
    for stage_name, exclude_nodes, use_per_channel in candidates:
        quantize_dynamic(
            model_input=str(fp32_onnx),
            model_output=str(int8_onnx),
            op_types_to_quantize=["MatMul", "Gemm"],
            nodes_to_exclude=exclude_nodes,
            per_channel=use_per_channel,
            reduce_range=True,
            weight_type=QuantType.QInt8,
        )
        agree = _check_fp32_int8_agreement(fp32_onnx, int8_onnx, tokenizer, probe_texts, temperature, max_seq_len)
        print(f"[export_onnx] {stage_name} (excluded {len(exclude_nodes)} nodes, per_channel={use_per_channel}) probe agreement: {agree:.4f}")
        if agree >= 0.995:
            break

    manifest = {
        "schema_version": 1,
        "model_id": model_id,
        "max_seq_len": max_seq_len,
        "temperature": temperature,
        "labels": list(LABELS),
        "default_thresholds": {
            "allow": DEFAULT_ALLOW_THRESHOLD,
            "deny": DEFAULT_DENY_THRESHOLD,
        },
        "sha256": sha256_file(int8_onnx),
    }
    (bundle_dir / "manifest.json").write_text(json.dumps(manifest, indent=2), encoding="utf-8")

    if golden_src and golden_out and golden_src.exists():
        generate_golden_parity(
            onnx_path=int8_onnx,
            tokenizer=tokenizer,
            temperature=temperature,
            max_seq_len=max_seq_len,
            src_jsonl=golden_src,
            out_jsonl=golden_out,
        )

    return manifest


def generate_golden_parity(
    onnx_path: Path,
    tokenizer: Any,
    temperature: float,
    max_seq_len: int,
    src_jsonl: Path,
    out_jsonl: Path,
    limit: int = 32,
) -> int:
    """Emit golden input_ids and calibrated probabilities for Phase 2 Rust parity tests."""
    sess = ort.InferenceSession(str(onnx_path), providers=["CPUExecutionProvider"])
    out_jsonl.parent.mkdir(parents=True, exist_ok=True)
    written = 0
    with src_jsonl.open("r", encoding="utf-8") as fin, out_jsonl.open("w", encoding="utf-8") as fout:
        for line in fin:
            if not line.strip() or written >= limit:
                continue
            rec = json.loads(line)
            enc = tokenizer(rec["text"], truncation=False, add_special_tokens=True)
            input_ids, attention_mask = truncate_head_tail_ids(
                enc["input_ids"], enc["attention_mask"], max_seq_len=max_seq_len
            )
            logits = sess.run(
                ["logits"],
                {
                    "input_ids": np.asarray([input_ids], dtype=np.int64),
                    "attention_mask": np.asarray([attention_mask], dtype=np.int64),
                },
            )[0][0]
            probs = F.softmax(torch.tensor(logits) / temperature, dim=-1).tolist()
            fout.write(
                json.dumps(
                    {
                        "tool_name": rec["tool_name"],
                        "read_only_hint": rec["read_only_hint"],
                        "arguments": rec["arguments"],
                        "workspace_root": rec["workspace_root"],
                        "text": rec["text"],
                        "input_ids": input_ids,
                        "probs": [round(float(p), 6) for p in probs],
                    },
                    ensure_ascii=False,
                )
                + "\n"
            )
            written += 1
    return written


def main() -> None:
    parser = argparse.ArgumentParser(description="Export ONNX INT8 bundle for Oort.")
    parser.add_argument("--model-dir", type=Path, default=Path("artifacts/approval_guard_fp32"))
    parser.add_argument("--bundle-dir", type=Path, default=Path("artifacts/oort-approval-guard-v1"))
    parser.add_argument("--golden-src", type=Path, default=Path("data/approval_guard/eval_contrastive.jsonl"))
    parser.add_argument("--golden-out", type=Path, default=Path("eval/golden_parity.jsonl"))
    args = parser.parse_args()
    manifest = export_bundle(
        model_dir=args.model_dir,
        bundle_dir=args.bundle_dir,
        golden_src=args.golden_src,
        golden_out=args.golden_out,
    )
    print(json.dumps(manifest, indent=2))


if __name__ == "__main__":
    main()
