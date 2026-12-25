use super::*;

#[test]
fn every_font_size_is_on_the_scale() {
    let css = css();
    let sizes = declarations(&css, "font-size:");
    assert!(!sizes.is_empty());
    for size in sizes {
        assert!(
            ["font-size: 12px;", "font-size: 13px;", "font-size: 1em;"].contains(&size),
            "{size}"
        );
    }
}

#[test]
fn font_weights_stay_on_the_three_step_scale() {
    let css = css();
    let weights = declarations(&css, "font-weight:");
    assert!(!weights.is_empty());
    for weight in weights {
        assert!(
            [
                "font-weight: 100 900;",
                "font-weight: 400;",
                "font-weight: 500;",
                "font-weight: 600;"
            ]
            .contains(&weight),
            "{weight}"
        );
    }
}
