use std::hint::black_box;

use monitor_core::models::UsageEntry;

fn make_entry_at(hours_ago: i64, input: u64, output: u64) -> UsageEntry {
    let ts = chrono::Utc::now() - chrono::Duration::hours(hours_ago);
    UsageEntry {
        timestamp: ts,
        model: "claude-sonnet-4-20250514".to_string(),
        input_tokens: input,
        output_tokens: output,
        cache_creation_tokens: 100,
        cache_read_tokens: 50,
        cost_usd: 0.0,
        message_id: String::new(),
        request_id: String::new(),
    }
}

fn bench_session_block_grouping() {
    let entries: Vec<UsageEntry> = (0..500)
        .map(|i| make_entry_at(i % 10, 1000 + i as u64, 500 + i as u64))
        .collect();

    let start = std::time::Instant::now();
    for _ in 0..1000 {
        let mut blocks: Vec<Vec<&UsageEntry>> = Vec::new();
        let window = chrono::Duration::hours(5);

        for entry in &entries {
            let placed = blocks.iter_mut().any(|block| {
                if let Some(first) = block.first() {
                    if (entry.timestamp - first.timestamp).abs() < window {
                        block.push(entry);
                        return true;
                    }
                }
                false
            });
            if !placed {
                blocks.push(vec![entry]);
            }
        }
        black_box(&blocks);
    }
    let elapsed = start.elapsed();
    println!(
        "session_block_grouping (500 entries): {:.2}us/op ({} ops in {:?})",
        elapsed.as_micros() as f64 / 1000.0,
        1000,
        elapsed
    );
}

fn bench_entry_parsing() {
    let json_line = r#"{"timestamp":"2026-03-29T10:00:00Z","model":"claude-sonnet-4-20250514","input_tokens":1500,"output_tokens":800,"cache_creation_tokens":100,"cache_read_tokens":50,"cost_usd":0.01,"message_id":"msg_1","request_id":"req_1"}"#;

    let start = std::time::Instant::now();
    for _ in 0..100_000 {
        let entry: UsageEntry = black_box(serde_json::from_str(json_line).unwrap());
        black_box(&entry);
    }
    let elapsed = start.elapsed();
    println!(
        "entry_parsing: {:.2}ns/op ({} ops in {:?})",
        elapsed.as_nanos() as f64 / 100_000.0,
        100_000,
        elapsed
    );
}

fn main() {
    println!("--- session block benchmarks ---\n");
    bench_session_block_grouping();
    bench_entry_parsing();
}
