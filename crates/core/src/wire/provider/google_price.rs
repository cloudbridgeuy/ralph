use crate::wire::price::{matches_prefix, ModelPrice, PriceEntry};
use chrono::NaiveDate;

const FLASH: &str = "gemini-3.8-flash";

fn price([input, cache_read, output]: [f64; 3]) -> ModelPrice {
    ModelPrice {
        input,
        cache_read,
        cache_writes: vec![],
        output,
    }
}

fn entry(model: &str, rates: [f64; 3]) -> PriceEntry {
    PriceEntry {
        model: model.to_string(),
        above_prompt_tokens: None,
        price: price(rates),
    }
}

pub(crate) fn entries() -> Vec<PriceEntry> {
    vec![
        entry("gemini-4-carbon", [4.0, 0.2, 20.0]),
        entry("gemini-4-argon", [4.0, 0.2, 20.0]),
        entry("gemini-4-neon", [3.0, 0.15, 15.0]),
        entry("gemini-4-hydrogen", [1.5, 0.075, 7.5]),
        entry(FLASH, [0.75, 0.075, 3.75]),
    ]
}

pub(crate) fn flash_price_on(model: &str, day: NaiveDate) -> Option<ModelPrice> {
    let cutover = NaiveDate::from_ymd_opt(2027, 1, 1)?;
    (day >= cutover && matches_prefix(model, FLASH)).then(|| price([1.50, 0.15, 7.50]))
}
