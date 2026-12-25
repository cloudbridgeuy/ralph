use super::*;

fn nav_hrefs(html: &str) -> Vec<String> {
    let start = html.find("<nav").unwrap();
    let end = html.find("</nav>").unwrap();
    html[start..end]
        .split("<a href=\"")
        .skip(1)
        .map(|link| link.split('"').next().unwrap().to_string())
        .collect()
}

fn screen_routes(js: &str) -> Vec<String> {
    let line = js
        .lines()
        .find(|l| l.starts_with("const SCREENS = ["))
        .unwrap();
    line.split('"')
        .skip(1)
        .step_by(2)
        .map(String::from)
        .collect()
}

#[test]
fn every_nav_href_maps_to_a_screen_or_the_catalogue() {
    let routes = screen_routes(&script());
    assert_eq!(routes[0], "/memory");
    let hrefs = nav_hrefs(&shell());
    for href in &hrefs {
        let known = href == "/catalogue"
            || href
                .strip_prefix('#')
                .is_some_and(|r| routes.iter().any(|s| s == r));
        assert!(known, "{href}");
    }
    for route in &routes {
        assert!(hrefs.contains(&format!("#{route}")), "{route}");
    }
}

#[test]
fn the_current_tab_is_ink_strong_with_an_accent_underline_and_numbers_are_muted() {
    let css = css();
    assert_declares(
        &css,
        ".nav a[aria-current=\"page\"]",
        "color: var(--r-ink-strong);",
    );
    assert_declares(&css, ".nav a[aria-current=\"page\"]", "font-weight: 600;");
    assert_declares(
        &css,
        ".nav a[aria-current=\"page\"]",
        "border-bottom-color: var(--r-accent);",
    );
    assert_declares(&css, ".nav .n", "color: var(--r-muted);");
    assert_declares(&css, ".nav .n", "margin-right: 1ch;");
}

#[test]
fn unknown_and_traversal_paths_find_nothing() {
    for path in [
        "/nope",
        "/assets/",
        "/assets/../index.html",
        "/assets/app.css/",
        "",
        "/index.html",
    ] {
        assert!(find(path).is_none(), "{path}");
    }
}

#[test]
fn every_path_is_unique_and_absolute() {
    assert!(!ASSETS.is_empty());
    for (at, asset) in ASSETS.iter().enumerate() {
        assert!(asset.path.starts_with('/'), "{}", asset.path);
        assert!(!asset.bytes.is_empty(), "{}", asset.path);
        assert!(ASSETS[at + 1..]
            .iter()
            .all(|other| other.path != asset.path));
    }
}

#[test]
fn the_skip_link_shows_on_focus_and_is_handled_without_a_hash_change() {
    let css = css();
    assert!(css.contains(".skip:focus-visible"));
    assert!(css.contains(".page-title"));
    let js = script();
    let start = js.find("function onSkip(event) {").unwrap();
    let body = &js[start..start + js[start..].find("\n}\n").unwrap()];
    assert!(body.contains("event.target.closest(\".skip\")"));
    assert!(body.contains("event.preventDefault();"));
    assert!(body.contains(r#"focusTarget(document.querySelector(".memory-content") || document.getElementById("main"))"#));
    assert!(js.contains("document.addEventListener(\"click\", onSkip);"));
}
