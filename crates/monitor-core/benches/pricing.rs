use std::hint::black_box;

use monitor_core::models::TokenCounts;
use monitor_core::pricing::PricingCalculator;

fn bench_calculate_cost() {
    let mut calc = PricingCalculator::new(None);

    let start = std::time::Instant::now();
    for i in 0..100_000u64 {
        black_box(calc.calculate_cost(
            "claude-sonnet-4-20250514",
            500 + (i % 100),
            200 + (i % 50),
            100,
            50,
        ));
    }
    let elapsed = start.elapsed();
    println!(
        "calculate_cost: {:.2}ns/op ({} ops in {:?})",
        elapsed.as_nanos() as f64 / 100_000.0,
        100_000,
        elapsed
    );
}

fn bench_token_counts_accumulation() {
    let start = std::time::Instant::now();
    for _ in 0..100_000 {
        let mut total = TokenCounts::default();
        for i in 0u64..100 {
            total.input_tokens += i;
            total.output_tokens += i * 2;
            total.cache_creation_tokens += i / 2;
            total.cache_read_tokens += i / 3;
        }
        black_box(&total);
    }
    let elapsed = start.elapsed();
    println!(
        "token_counts_accumulation: {:.2}ns/op ({} ops in {:?})",
        elapsed.as_nanos() as f64 / 100_000.0,
        100_000,
        elapsed
    );
}

fn main() {
    println!("--- monitor-core benchmarks ---\n");
    bench_calculate_cost();
    bench_token_counts_accumulation();
}
