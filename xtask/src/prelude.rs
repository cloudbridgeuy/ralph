pub use anstream::println as aprintln;

pub mod colors {
    pub const RESET: &str = "\x1b[0m";

    pub const TKN_RED: &str = "\x1b[38;2;247;118;142m";
    pub const TKN_GREEN: &str = "\x1b[38;2;158;206;106m";
    pub const TKN_YELLOW: &str = "\x1b[38;2;224;175;104m";
    pub const TKN_BLUE: &str = "\x1b[38;2;122;162;247m";
    pub const TKN_CYAN: &str = "\x1b[38;2;125;207;255m";
}

pub fn p_g(text: &str) -> String {
    format!("{}{}{}", colors::TKN_GREEN, text, colors::RESET)
}

pub fn p_r(text: &str) -> String {
    format!("{}{}{}", colors::TKN_RED, text, colors::RESET)
}

pub fn p_y(text: &str) -> String {
    format!("{}{}{}", colors::TKN_YELLOW, text, colors::RESET)
}

pub fn p_b(text: &str) -> String {
    format!("{}{}{}", colors::TKN_BLUE, text, colors::RESET)
}

pub fn p_c(text: &str) -> String {
    format!("{}{}{}", colors::TKN_CYAN, text, colors::RESET)
}
