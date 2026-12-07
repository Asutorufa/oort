"""Incremental fine-tuning & pre-promotion regression gate for OnnxLocalReviewer (#81).

Reads untrained rows from `approval_feedback` in `oort.db`, mixes them with
`replay_buffer.jsonl` at a 1:2 ratio, fine-tunes only the top 2 encoder layers +
classification head (`lr=1e-5`, 2-3 epochs), verifies zero `Deny -> Allow`
regressions via `eval/run_benchmark.py`, and triggers `POST /api/approval-rules/reviewer/reload`.
"""

from __future__ import annotations

import argparse
import json
import shutil
import sqlite3
import sys
from pathlib import Path
from typing import Any

import torch
from torch.utils.data import DataLoader
from transformers import AutoModelForSequenceClassification, AutoTokenizer

ROOT = Path(__file__).resolve().parents[1]
if str(ROOT) not in sys.path:
    sys.path.insert(0, str(ROOT))

from eval.run_benchmark import evaluate_bundle
from ml.approval_guard.export_onnx import export_bundle
from ml.approval_guard.serializer import LABEL_TO_ID
from ml.approval_guard.train import (
    ApprovalJsonlDataset,
    AsymmetricSafetyLoss,
    collate_batch,
    collect_val_logits,
    fit_temperature,
)


def load_feedback_records(db_path: Path) -> list[dict[str, Any]]:
    conn = sqlite3.connect(str(db_path))
    conn.row_factory = sqlite3.Row
    try:
        rows = conn.execute(
            "SELECT id, normalized_input, final_label, sample_weight "
            "FROM approval_feedback WHERE trained_in_version IS NULL "
            "ORDER BY created_at ASC"
        ).fetchall()
    finally:
        conn.close()

    records: list[dict[str, Any]] = []
    for row in rows:
        lbl = row["final_label"]
        if lbl not in LABEL_TO_ID:
            continue
        records.append(
            {
                "id": row["id"],
                "text": row["normalized_input"],
                "label": lbl,
                "label_id": LABEL_TO_ID[lbl],
                "sample_weight": float(row["sample_weight"]),
            }
        )
    return records


def freeze_lower_layers(model: torch.nn.Module, unfreeze_top_n: int = 2) -> None:
    for param in model.parameters():
        param.requires_grad = False
    # Always unfreeze classification head / pooler
    for name, param in model.named_parameters():
        if name.startswith(("classifier.", "pooler.")):
            param.requires_grad = True
    # Unfreeze top N transformer encoder layers
    layer_indices: list[int] = []
    for name, _ in model.named_parameters():
        if ".encoder.layer." in name:
            try:
                idx = int(name.split(".encoder.layer.")[1].split(".")[0])
                layer_indices.append(idx)
            except (IndexError, ValueError):
                pass
    if layer_indices:
        max_idx = max(layer_indices)
        min_unfreeze = max(0, max_idx - unfreeze_top_n + 1)
        for name, param in model.named_parameters():
            if ".encoder.layer." in name:
                try:
                    idx = int(name.split(".encoder.layer.")[1].split(".")[0])
                    if idx >= min_unfreeze:
                        param.requires_grad = True
                except (IndexError, ValueError):
                    pass


def run_incremental_update(
    db_path: Path,
    model_dir: Path,
    bundle_dir: Path,
    data_dir: Path,
    epochs: int = 3,
    lr: float = 1e-5,
    reload_url: str | None = None,
) -> bool:
    feedback = load_feedback_records(db_path)
    if not feedback:
        print("[train_incremental] no untrained feedback rows found; skipping")
        return True

    replay_path = data_dir / "replay_buffer.jsonl"
    replay = [
        json.loads(line)
        for line in replay_path.read_text(encoding="utf-8").splitlines()
        if line.strip()
    ]
    # 1:2 feedback to replay ratio
    mixed = list(feedback) + replay[: len(feedback) * 2]
    work_dir = bundle_dir.parent / "_incremental_work"
    work_dir.mkdir(parents=True, exist_ok=True)
    mixed_jsonl = work_dir / "train_inc.jsonl"
    with mixed_jsonl.open("w", encoding="utf-8") as f:
        for rec in mixed:
            f.write(json.dumps(rec, ensure_ascii=False) + "\n")

    device = torch.device("cuda" if torch.cuda.is_available() else "cpu")
    tokenizer = AutoTokenizer.from_pretrained(model_dir)
    model = AutoModelForSequenceClassification.from_pretrained(model_dir).float().to(device)
    freeze_lower_layers(model, unfreeze_top_n=2)

    train_ds = ApprovalJsonlDataset(mixed_jsonl, tokenizer)
    val_ds = ApprovalJsonlDataset(data_dir / "val.jsonl", tokenizer)
    pad_id = tokenizer.pad_token_id or 0
    train_loader = DataLoader(train_ds, batch_size=16, shuffle=True, collate_fn=lambda b: collate_batch(b, pad_id))
    val_loader = DataLoader(val_ds, batch_size=16, shuffle=False, collate_fn=lambda b: collate_batch(b, pad_id))

    criterion = AsymmetricSafetyLoss(cost_alpha=0.25).to(device)
    optimizer = torch.optim.AdamW([p for p in model.parameters() if p.requires_grad], lr=lr, weight_decay=0.01)

    for epoch in range(1, epochs + 1):
        model.train()
        for batch in train_loader:
            optimizer.zero_grad()
            logits = model(
                input_ids=batch["input_ids"].to(device),
                attention_mask=batch["attention_mask"].to(device),
            ).logits
            loss = criterion(logits, batch["labels"].to(device))
            loss.backward()
            torch.nn.utils.clip_grad_norm_(model.parameters(), 1.0)
            optimizer.step()
        print(f"[train_incremental] epoch={epoch}/{epochs} done")

    val_logits, val_labels = collect_val_logits(model, val_loader, device)
    temperature, _ece_before, ece_after = fit_temperature(val_logits, val_labels)
    if ece_after >= 0.03:
        print(f"[train_incremental] REJECTED: val ECE={ece_after:.4f} >= 0.03")
        return False

    fp32_candidate = work_dir / "fp32_candidate"
    bundle_candidate = work_dir / "bundle_candidate"
    fp32_candidate.mkdir(parents=True, exist_ok=True)
    model.save_pretrained(fp32_candidate)
    tokenizer.save_pretrained(fp32_candidate)
    (fp32_candidate / "calibration.json").write_text(
        json.dumps({"temperature": temperature, "max_seq_len": 512}, indent=2),
        encoding="utf-8",
    )

    manifest = export_bundle(fp32_candidate, bundle_candidate)
    passed, report = evaluate_bundle(data_dir, bundle_candidate, fp32_dir=fp32_candidate)
    if not passed:
        print(f"[train_incremental] REJECTED by regression gate: {report.get('failures')}")
        return False

    # Promote atomically
    if bundle_dir.exists():
        backup = bundle_dir.with_name(f"{bundle_dir.name}.bak")
        if backup.exists():
            shutil.rmtree(backup)
        shutil.move(str(bundle_dir), str(backup))
    shutil.move(str(bundle_candidate), str(bundle_dir))

    # Mark feedback rows as trained
    version_tag = f"inc-{manifest['sha256'][:12]}"
    conn = sqlite3.connect(str(db_path))
    try:
        conn.executemany(
            "UPDATE approval_feedback SET trained_in_version = ? WHERE id = ?",
            [(version_tag, rec["id"]) for rec in feedback],
        )
        conn.commit()
    finally:
        conn.close()

    if reload_url:
        import urllib.request

        req = urllib.request.Request(
            reload_url,
            data=json.dumps({"model_dir": str(bundle_dir)}).encode("utf-8"),
            headers={"Content-Type": "application/json"},
            method="POST",
        )
        with urllib.request.urlopen(req, timeout=15) as resp:
            print(f"[train_incremental] reload status={resp.status}")

    print(f"[train_incremental] promoted {version_tag} ({len(feedback)} feedback samples)")
    return True


def main() -> None:
    parser = argparse.ArgumentParser(description="Incremental fine-tuning for OnnxLocalReviewer.")
    parser.add_argument("--db", type=Path, default=Path("oort.db"))
    parser.add_argument("--model-dir", type=Path, default=Path("artifacts/approval_guard_fp32"))
    parser.add_argument("--bundle-dir", type=Path, default=Path.home() / ".oort" / "models" / "approval-guard-v1")
    parser.add_argument("--data-dir", type=Path, default=Path("data/approval_guard"))
    parser.add_argument("--reload-url", type=str, default="http://127.0.0.1:3000/api/approval-rules/reviewer/reload")
    args = parser.parse_args()
    ok = run_incremental_update(
        db_path=args.db,
        model_dir=args.model_dir,
        bundle_dir=args.bundle_dir,
        data_dir=args.data_dir,
        reload_url=args.reload_url,
    )
    if not ok:
        sys.exit(1)


if __name__ == "__main__":
    main()
