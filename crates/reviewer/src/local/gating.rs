//! From tokens and logits to a verdict: truncation, softmax and the confidence thresholds.

use crate::ReviewVerdict;

pub fn truncate_head_tail(
    input_ids: &[i64],
    attention_mask: &[i64],
    max_seq_len: usize,
    head_len: usize,
) -> (Vec<i64>, Vec<i64>) {
    if input_ids.len() <= max_seq_len {
        return (input_ids.to_vec(), attention_mask.to_vec());
    }
    let tail_len = max_seq_len.saturating_sub(head_len);
    if tail_len == 0 {
        return (
            input_ids[..max_seq_len].to_vec(),
            attention_mask[..max_seq_len].to_vec(),
        );
    }
    let mut out_ids = Vec::with_capacity(max_seq_len);
    out_ids.extend_from_slice(&input_ids[..head_len]);
    out_ids.extend_from_slice(&input_ids[input_ids.len() - tail_len..]);

    let mut out_mask = Vec::with_capacity(max_seq_len);
    out_mask.extend_from_slice(&attention_mask[..head_len]);
    out_mask.extend_from_slice(&attention_mask[attention_mask.len() - tail_len..]);
    (out_ids, out_mask)
}

pub fn softmax_with_temperature(logits: [f32; 3], temperature: f32) -> [f32; 3] {
    let t = temperature.max(1e-6);
    let scaled = [logits[0] / t, logits[1] / t, logits[2] / t];
    let max_v = scaled[0].max(scaled[1]).max(scaled[2]);
    let exps = [
        (scaled[0] - max_v).exp(),
        (scaled[1] - max_v).exp(),
        (scaled[2] - max_v).exp(),
    ];
    let sum = exps[0] + exps[1] + exps[2];
    [exps[0] / sum, exps[1] / sum, exps[2] / sum]
}

pub fn apply_confidence_gating(
    probs: [f32; 3],
    allow_threshold: f32,
    allow_max_deny: f32,
    deny_threshold: f32,
) -> ReviewVerdict {
    let [p_allow, _p_ask, p_deny] = probs;
    if p_allow >= allow_threshold && p_deny <= allow_max_deny {
        ReviewVerdict::Allow {
            reason: format!("local onnx allow (p={p_allow:.3})"),
        }
    } else if p_deny >= deny_threshold {
        ReviewVerdict::Deny {
            reason: format!("local onnx deny (p={p_deny:.3})"),
        }
    } else {
        ReviewVerdict::Ask {
            reason: format!("local onnx uncertain (allow={p_allow:.3}, deny={p_deny:.3})"),
        }
    }
}
