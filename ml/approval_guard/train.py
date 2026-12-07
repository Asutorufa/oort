"""Train nreimers/MiniLM-L6-H384-uncased with asymmetric safety loss and temperature calibration."""

from __future__ import annotations

import argparse
import json
from pathlib import Path
from typing import Any

import numpy as np
import torch
import torch.nn as nn
import torch.nn.functional as F
from torch.utils.data import DataLoader, Dataset
from transformers import (
    AutoConfig,
    AutoModelForSequenceClassification,
    AutoTokenizer,
    get_cosine_schedule_with_warmup,
)

from .serializer import LABELS, truncate_head_tail_ids

DEFAULT_BACKBONE = "nreimers/MiniLM-L6-H384-uncased"

# Asymmetric cost matrix C[true_label, pred_label] for [allow=0, ask=1, deny=2]:
#   Deny -> Allow: 10x
#   Ask  -> Allow: 5x
#   Allow -> Ask:  1x
COST_MATRIX = torch.tensor(
    [
        [0.0, 1.0, 2.0],   # true = allow
        [5.0, 0.0, 1.0],   # true = ask
        [10.0, 2.0, 0.0],  # true = deny
    ],
    dtype=torch.float32,
)


class AsymmetricSafetyLoss(nn.Module):
    """Cross-entropy combined with expected asymmetric misclassification penalty."""

    def __init__(self, cost_alpha: float = 0.5) -> None:
        super().__init__()
        self.cost_alpha = cost_alpha
        self.register_buffer("cost_matrix", COST_MATRIX)

    def forward(self, logits: torch.Tensor, targets: torch.Tensor) -> torch.Tensor:
        ce = F.cross_entropy(logits, targets)
        probs = F.softmax(logits, dim=-1)
        row_costs = self.cost_matrix[targets]  # (B, 3)
        expected_cost = (probs * row_costs).sum(dim=-1).mean()
        return ce + self.cost_alpha * expected_cost


class ApprovalJsonlDataset(Dataset):
    def __init__(self, path: Path, tokenizer: Any, max_seq_len: int = 512, head_len: int = 384) -> None:
        self.records: list[dict[str, Any]] = []
        with path.open("r", encoding="utf-8") as f:
            for line in f:
                if line.strip():
                    self.records.append(json.loads(line))
        self.tokenizer = tokenizer
        self.max_seq_len = max_seq_len
        self.head_len = head_len

    def __len__(self) -> int:
        return len(self.records)

    def __getitem__(self, idx: int) -> dict[str, Any]:
        rec = self.records[idx]
        enc = self.tokenizer(
            rec["text"],
            truncation=False,
            add_special_tokens=True,
        )
        input_ids, attention_mask = truncate_head_tail_ids(
            enc["input_ids"],
            enc["attention_mask"],
            max_seq_len=self.max_seq_len,
            head_len=self.head_len,
        )
        return {
            "input_ids": input_ids,
            "attention_mask": attention_mask,
            "label": int(rec["label_id"]),
        }


def collate_batch(batch: list[dict[str, Any]], pad_token_id: int) -> dict[str, torch.Tensor]:
    max_len = max(len(x["input_ids"]) for x in batch)
    input_ids, attention_mask, labels = [], [], []
    for item in batch:
        pad = max_len - len(item["input_ids"])
        input_ids.append(item["input_ids"] + [pad_token_id] * pad)
        attention_mask.append(item["attention_mask"] + [0] * pad)
        labels.append(item["label"])
    return {
        "input_ids": torch.tensor(input_ids, dtype=torch.long),
        "attention_mask": torch.tensor(attention_mask, dtype=torch.long),
        "labels": torch.tensor(labels, dtype=torch.long),
    }


def compute_ece(probs: np.ndarray, labels: np.ndarray, n_bins: int = 15) -> float:
    """Expected Calibration Error (ECE) over top-predicted confidence."""
    confidences = probs.max(axis=1)
    predictions = probs.argmax(axis=1)
    accuracies = (predictions == labels).astype(np.float64)
    bin_edges = np.linspace(0.0, 1.0, n_bins + 1)
    ece = 0.0
    for i in range(n_bins):
        mask = (confidences > bin_edges[i]) & (confidences <= bin_edges[i + 1])
        if np.any(mask):
            ece += (np.sum(mask) / len(labels)) * abs(accuracies[mask].mean() - confidences[mask].mean())
    return float(ece)


def fit_temperature(logits: torch.Tensor, labels: torch.Tensor) -> tuple[float, float, float]:
    """Fit scalar temperature T > 0 on validation logits by minimizing NLL."""
    logits_cpu = logits.detach().cpu().float()
    labels_cpu = labels.detach().cpu().long()
    ece_before = compute_ece(F.softmax(logits_cpu, dim=-1).numpy(), labels_cpu.numpy())

    log_temp = nn.Parameter(torch.zeros(1))
    optimizer = torch.optim.LBFGS([log_temp], lr=0.05, max_iter=100)

    def closure() -> torch.Tensor:
        optimizer.zero_grad()
        temp = torch.exp(log_temp).clamp(0.8, 1.15)
        loss = F.cross_entropy(logits_cpu / temp, labels_cpu)
        loss.backward()
        return loss

    optimizer.step(closure)
    temperature = float(torch.exp(log_temp).clamp(0.8, 1.15).item())
    ece_after = compute_ece(F.softmax(logits_cpu / temperature, dim=-1).numpy(), labels_cpu.numpy())
    return temperature, ece_before, ece_after


@torch.no_grad()
def collect_val_logits(
    model: nn.Module,
    loader: DataLoader,
    device: torch.device,
) -> tuple[torch.Tensor, torch.Tensor]:
    model.eval()
    all_logits, all_labels = [], []
    for batch in loader:
        outputs = model(
            input_ids=batch["input_ids"].to(device),
            attention_mask=batch["attention_mask"].to(device),
        )
        all_logits.append(outputs.logits.cpu())
        all_labels.append(batch["labels"].cpu())
    return torch.cat(all_logits, dim=0), torch.cat(all_labels, dim=0)


def train(
    data_dir: Path,
    out_dir: Path,
    backbone: str = DEFAULT_BACKBONE,
    epochs: int = 8,
    batch_size: int = 16,
    lr: float = 4e-5,
    max_seq_len: int = 512,
    dropout: float = 0.15,
) -> dict[str, Any]:
    device = torch.device("cuda" if torch.cuda.is_available() else "cpu")
    use_bf16 = device.type == "cuda" and torch.cuda.is_bf16_supported()

    tokenizer = AutoTokenizer.from_pretrained(backbone)
    config = AutoConfig.from_pretrained(
        backbone,
        num_labels=len(LABELS),
        id2label={i: lbl for i, lbl in enumerate(LABELS)},
        label2id={lbl: i for i, lbl in enumerate(LABELS)},
        hidden_dropout_prob=dropout,
        attention_probs_dropout_prob=dropout,
    )
    model = AutoModelForSequenceClassification.from_pretrained(backbone, config=config).float().to(device)

    train_ds = ApprovalJsonlDataset(data_dir / "train.jsonl", tokenizer, max_seq_len=max_seq_len)
    val_ds = ApprovalJsonlDataset(data_dir / "val.jsonl", tokenizer, max_seq_len=max_seq_len)
    pad_id = tokenizer.pad_token_id or 0

    train_loader = DataLoader(
        train_ds,
        batch_size=batch_size,
        shuffle=True,
        collate_fn=lambda b: collate_batch(b, pad_id),
    )
    val_loader = DataLoader(
        val_ds,
        batch_size=batch_size,
        shuffle=False,
        collate_fn=lambda b: collate_batch(b, pad_id),
    )

    criterion = AsymmetricSafetyLoss(cost_alpha=0.25).to(device)
    optimizer = torch.optim.AdamW(model.parameters(), lr=lr, weight_decay=0.01)
    total_steps = max(len(train_loader) * epochs, 1)
    scheduler = get_cosine_schedule_with_warmup(
        optimizer,
        num_warmup_steps=int(0.1 * total_steps),
        num_training_steps=total_steps,
    )

    best_val_acc = -1.0
    best_state: dict[str, torch.Tensor] | None = None

    for epoch in range(1, epochs + 1):
        model.train()
        running_loss = 0.0
        for batch in train_loader:
            optimizer.zero_grad()
            with torch.amp.autocast("cuda", dtype=torch.bfloat16, enabled=use_bf16):
                outputs = model(
                    input_ids=batch["input_ids"].to(device),
                    attention_mask=batch["attention_mask"].to(device),
                )
                loss = criterion(outputs.logits, batch["labels"].to(device))
            loss.backward()
            torch.nn.utils.clip_grad_norm_(model.parameters(), 1.0)
            optimizer.step()
            scheduler.step()
            running_loss += float(loss.item())

        val_logits, val_labels = collect_val_logits(model, val_loader, device)
        val_preds = val_logits.argmax(dim=-1)
        val_acc = float((val_preds == val_labels).float().mean().item())
        print(f"epoch={epoch}/{epochs} train_loss={running_loss / max(len(train_loader), 1):.4f} val_acc={val_acc:.4f}")
        if val_acc >= best_val_acc:
            best_val_acc = val_acc
            best_state = {k: v.detach().cpu().clone() for k, v in model.state_dict().items()}

    if best_state is not None:
        model.load_state_dict({k: v.to(device) for k, v in best_state.items()})

    val_logits, val_labels = collect_val_logits(model, val_loader, device)
    temperature, ece_before, ece_after = fit_temperature(val_logits, val_labels)
    print(f"temperature={temperature:.4f} ece_before={ece_before:.4f} ece_after={ece_after:.4f}")

    out_dir.mkdir(parents=True, exist_ok=True)
    model.save_pretrained(out_dir)
    tokenizer.save_pretrained(out_dir)
    calib = {
        "temperature": temperature,
        "ece_before": ece_before,
        "ece_after": ece_after,
        "max_seq_len": max_seq_len,
        "backbone": backbone,
    }
    (out_dir / "calibration.json").write_text(json.dumps(calib, indent=2), encoding="utf-8")
    return calib


def main() -> None:
    parser = argparse.ArgumentParser(description="Train Oort approval guard model.")
    parser.add_argument("--data-dir", type=Path, default=Path("data/approval_guard"))
    parser.add_argument("--out-dir", type=Path, default=Path("artifacts/approval_guard_fp32"))
    parser.add_argument("--backbone", type=str, default=DEFAULT_BACKBONE)
    parser.add_argument("--epochs", type=int, default=8)
    parser.add_argument("--batch-size", type=int, default=16)
    parser.add_argument("--lr", type=float, default=4e-5)
    args = parser.parse_args()
    train(
        data_dir=args.data_dir,
        out_dir=args.out_dir,
        backbone=args.backbone,
        epochs=args.epochs,
        batch_size=args.batch_size,
        lr=args.lr,
    )


if __name__ == "__main__":
    main()
