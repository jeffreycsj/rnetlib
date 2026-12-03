//! Shared exposition helpers for low-cardinality runtime metrics.
use crate::LatencySnapshot;
use std::fmt::Write;

/// Writes HELP and TYPE for one contiguous metric family. `name` must be a valid
/// static Prometheus identifier and `kind` one of counter, gauge or summary.
pub fn metric_header(output: &mut String, name: &str, kind: &str) {
    let subject = name
        .strip_prefix("rnet_")
        .unwrap_or(name)
        .trim_end_matches("_total")
        .replace('_', " ");
    let description = match kind {
        "counter" => format!("Lifetime cumulative count of {subject}."),
        "summary" => format!("Lifetime approximate quantiles of {subject}; observations are local, not aggregateable across runtimes."),
        _ => format!("Runtime-local {subject}; a peak or maximum retains its historical high value."),
    };
    let _ = writeln!(output, "# HELP {name} {description}\n# TYPE {name} {kind}");
}

/// Writes a single unlabeled counter or gauge without resetting its source.
pub fn metric_scalar(output: &mut String, name: &str, kind: &str, value: impl std::fmt::Display) {
    metric_header(output, name, kind);
    let _ = writeln!(output, "{name} {value}");
}

/// Writes approximate lifetime quantiles and count as a summary, with maxima in
/// a separate gauge family. Durations use seconds; Rust/ABI snapshots remain in
/// microseconds. No sum is invented: the underlying histogram does not retain it.
/// `base` excludes the unit suffix. Label strings are trusted static label sets
/// without braces; callers must escape any dynamic label values before passing them.
pub fn metric_latencies(output: &mut String, base: &str, values: &[(&str, LatencySnapshot)]) {
    let name = format!("{base}_seconds");
    metric_header(output, &name, "summary");
    for (labels, latency) in values {
        let separator = if labels.is_empty() { "" } else { "," };
        for (quantile, value) in [
            ("0.5", latency.p50_us),
            ("0.9", latency.p90_us),
            ("0.95", latency.p95_us),
            ("0.99", latency.p99_us),
            ("0.999", latency.p999_us),
        ] {
            let _ = writeln!(
                output,
                "{name}{{{labels}{separator}quantile=\"{quantile}\"}} {}",
                value as f64 / 1_000_000.0
            );
        }
        let labels = if labels.is_empty() {
            String::new()
        } else {
            format!("{{{labels}}}")
        };
        let _ = writeln!(output, "{name}_count{labels} {}", latency.sample_count);
    }
    let maximum = format!("{base}_max_seconds");
    metric_header(output, &maximum, "gauge");
    for (labels, latency) in values {
        let labels = if labels.is_empty() {
            String::new()
        } else {
            format!("{{{labels}}}")
        };
        let _ = writeln!(
            output,
            "{maximum}{labels} {}",
            latency.max_us as f64 / 1_000_000.0
        );
    }
}
