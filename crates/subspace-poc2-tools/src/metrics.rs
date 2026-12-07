//! Block import times from a node's Prometheus endpoint.
//!
//! Substrate's import queue records, for every block it imports:
//! - `substrate_block_verification_and_import_time` (histogram, seconds): `Verifier::verify`
//!   (header, pre-digest, proof of space, no piece check) plus `BlockImport::import_block`, which
//!   for Subspace is `SubspaceBlockImport`: the full `verify_solution` with the piece check
//!   (data-slot witness, live set, data segment commitment) and runtime execution;
//! - `substrate_block_verification_time{result="success"}` (histogram, seconds): the verifier
//!   alone.
//!
//! Only blocks that come through the import queue are recorded: blocks from the network. A
//! node's own blocks are imported directly by its slot worker and are not. On a single-node dev
//! chain, run a second, non-farming node that syncs from the first and scrape that one (see the
//! README).
//!
//! The scraper polls the endpoint, and each time the sample count grows by one it attributes the
//! growth of the sum to the node's best block at that moment.

use anyhow::{Context, anyhow, bail};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::Duration;

/// Import time histogram (verifier and block import)
pub const IMPORT_TIME: &str = "substrate_block_verification_and_import_time";
/// Verifier time histogram
pub const VERIFICATION_TIME: &str = "substrate_block_verification_time";

/// Fetch a Prometheus text page over plain HTTP, e.g. `http://127.0.0.1:9616/metrics`
pub fn fetch(url: &str) -> anyhow::Result<String> {
    let rest = url
        .strip_prefix("http://")
        .ok_or_else(|| anyhow!("only http:// metrics URLs are supported"))?;
    let (host, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, "/metrics"),
    };
    let mut stream = TcpStream::connect(host).with_context(|| format!("connecting to {host}"))?;
    stream.set_read_timeout(Some(Duration::from_secs(10)))?;
    write!(
        stream,
        "GET {path} HTTP/1.0\r\nHost: {host}\r\nAccept: text/plain\r\n\r\n"
    )?;
    let mut response = Vec::new();
    stream.read_to_end(&mut response)?;
    let response = String::from_utf8_lossy(&response);
    let (head, body) = response
        .split_once("\r\n\r\n")
        .ok_or_else(|| anyhow!("malformed HTTP response"))?;
    if !head.starts_with("HTTP/1.1 200") && !head.starts_with("HTTP/1.0 200") {
        bail!(
            "metrics request failed: {}",
            head.lines().next().unwrap_or_default()
        );
    }
    Ok(body.to_string())
}

/// Value of the first sample of `name` whose labels contain every `label=value` pair in
/// `labels` (sum and count of histograms are `<name>_sum` and `<name>_count`).
pub fn sample(page: &str, name: &str, labels: &[(&str, &str)]) -> Option<f64> {
    page.lines()
        .filter(|line| !line.starts_with('#'))
        .find_map(|line| {
            let rest = line.strip_prefix(name)?;
            let (label_text, value) = if let Some(rest) = rest.strip_prefix('{') {
                let end = rest.find('}')?;
                (&rest[..end], rest[end + 1..].trim())
            } else if rest.starts_with(' ') {
                ("", rest.trim())
            } else {
                // Another metric with this prefix
                return None;
            };
            let matches = labels
                .iter()
                .all(|(k, v)| label_text.split(',').any(|l| l == format!("{k}=\"{v}\"")));
            if !matches {
                return None;
            }
            value.split_whitespace().next()?.parse().ok()
        })
}

/// Sum and count of a histogram
pub fn histogram(page: &str, name: &str, labels: &[(&str, &str)]) -> Option<(f64, u64)> {
    let sum = sample(page, &format!("{name}_sum"), labels)?;
    let count = sample(page, &format!("{name}_count"), labels)?;
    Some((sum, count as u64))
}

/// Best block height reported by the node
pub fn best_height(page: &str) -> Option<u64> {
    sample(page, "substrate_block_height", &[("status", "best")]).map(|v| v as u64)
}

/// Median, 90th percentile and mean of a sample set (milliseconds in, milliseconds out)
pub fn summary(values: &[f64]) -> Option<(f64, f64, f64)> {
    if values.is_empty() {
        return None;
    }
    let mut sorted = values.to_vec();
    sorted.sort_by(f64::total_cmp);
    let at = |q: f64| sorted[((sorted.len() - 1) as f64 * q).round() as usize];
    let mean = sorted.iter().sum::<f64>() / sorted.len() as f64;
    Some((at(0.5), at(0.9), mean))
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE: &str = r#"# HELP substrate_block_verification_and_import_time Time taken to verify and import blocks
# TYPE substrate_block_verification_and_import_time histogram
substrate_block_verification_and_import_time_bucket{chain="subspace_dev",le="0.005"} 0
substrate_block_verification_and_import_time_sum{chain="subspace_dev"} 1.25
substrate_block_verification_and_import_time_count{chain="subspace_dev"} 10
substrate_block_verification_time_sum{chain="subspace_dev",result="success"} 0.5
substrate_block_verification_time_count{chain="subspace_dev",result="success"} 10
substrate_block_verification_time_sum{chain="subspace_dev",result="failure"} 0.1
substrate_block_verification_time_count{chain="subspace_dev",result="failure"} 1
substrate_block_height{chain="subspace_dev",status="best"} 123
substrate_block_height{chain="subspace_dev",status="finalized"} 100
plain_metric 7
"#;

    #[test]
    fn parses_samples() {
        assert_eq!(histogram(PAGE, IMPORT_TIME, &[]), Some((1.25, 10)));
        assert_eq!(
            histogram(PAGE, VERIFICATION_TIME, &[("result", "failure")]),
            Some((0.1, 1))
        );
        assert_eq!(
            histogram(PAGE, VERIFICATION_TIME, &[("result", "success")]),
            Some((0.5, 10))
        );
        assert_eq!(best_height(PAGE), Some(123));
        assert_eq!(sample(PAGE, "plain_metric", &[]), Some(7.0));
        assert_eq!(sample(PAGE, "plain", &[]), None);
    }

    #[test]
    fn summaries() {
        assert_eq!(summary(&[]), None);
        let (median, p90, mean) = summary(&[1.0, 2.0, 3.0, 4.0, 100.0]).unwrap();
        assert_eq!(median, 3.0);
        assert_eq!(p90, 100.0);
        assert_eq!(mean, 22.0);
    }
}
