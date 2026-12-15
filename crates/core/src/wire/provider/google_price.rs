use crate::wire::price::{ModelPrice, PriceEntry};

fn entry(model: &str, [input, cache_read, output]: [f64; 3]) -> PriceEntry {
    PriceEntry {
        model: model.to_string(),
        above_prompt_tokens: None,
        price: ModelPrice {
            input,
            cache_read,
            cache_writes: vec![],
            output,
        },
    }
}

pub(crate) fn entries() -> Vec<PriceEntry> {
    vec![
        entry("gemini-4-carbon", [4.0, 0.2, 20.0]),
        entry("gemini-4-argon", [4.0, 0.2, 20.0]),
        entry("gemini-4-neon", [3.0, 0.15, 15.0]),
        entry("gemini-4-hydrogen", [1.5, 0.075, 7.5]),
        entry("gemini-3.8-flash", [0.75, 0.075, 3.75]),
    ]
}
