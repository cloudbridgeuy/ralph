use crate::chat::session::store_dir;
use crate::cli::{UsageArgs, UsageCommand};
use crate::render::image::{detect, draw_png, ImageBounds};
use crate::render::svg_picture::rasterize_svg;
use chrono::Local;
use ralph_core::wire::provider::{provider, ProviderId};
use ralph_core::wire::view::Pricing;
use ralph_core::worker::workers_log_path;
use ralph_core::worker::TicketKeys;
use ralph_core::worker_costs::usage_report::text::{
    chart, choose, render, stores_to_read, Inputs, Output, View,
};
use ralph_core::worker_costs::usage_report::{compare::compare, parse, Dim, Filter};
use ralph_server::chat::memory::read_optional;
use ralph_server::config::{configured_ledger, ledger_path, AppConfig};
use ralph_server::paths::{absolute_from, config_dir};
use std::error::Error;
use std::io::{ErrorKind, IsTerminal};
use std::{
    fs,
    path::{Path, PathBuf},
};
use unicode_width::UnicodeWidthStr;

enum Request {
    Standard(View),
    Compare(Option<PathBuf>),
}

fn request_of(
    command: Option<UsageCommand>,
    png: Option<&Path>,
) -> Result<Request, Box<dyn Error>> {
    let request = match command {
        None | Some(UsageCommand::Daily) => Request::Standard(View::Daily),
        Some(UsageCommand::By { dim }) => Request::Standard(View::By(Dim::from(dim))),
        Some(UsageCommand::Cache) => Request::Standard(View::Cache),
        Some(UsageCommand::Compare { against }) => Request::Compare(against),
    };
    if matches!(request, Request::Compare(_)) && png.is_some() {
        return Err("the compare view has no chart".into());
    }
    Ok(request)
}

type ComparisonFiles = (String, Option<String>);

fn comparison_files(
    path: &Path,
    against: Option<&Path>,
) -> Result<Option<ComparisonFiles>, Box<dyn Error>> {
    let Some(against) = against else {
        return Ok(read_ledger(path)?.map(|first| (first, None)));
    };
    Ok(Some((read_required(path)?, Some(read_required(against)?))))
}

fn read_required(path: &Path) -> Result<String, Box<dyn Error>> {
    read_ledger(path)?.ok_or_else(|| format!("No usage ledger at {}.", path.display()).into())
}

fn comparison_text(
    files: &ComparisonFiles,
    filter: &Filter,
    pricing: &Pricing,
    tickets: &TicketKeys,
) -> String {
    let first = compare(&parse(&files.0, &[], tickets), filter, pricing);
    match &files.1 {
        None => first,
        Some(second) => {
            let second = compare(&parse(second, &[], tickets), filter, pricing);
            comparison_columns(&first, &second)
        }
    }
}

fn comparison_columns(first: &str, second: &str) -> String {
    let left: Vec<_> = first.lines().collect();
    let right: Vec<_> = second.lines().collect();
    let compatible = left.len() == right.len()
        && left.iter().zip(&right).all(|(a, b)| {
            (a.starts_with("model ") && b.starts_with("model "))
                || a.split_once(':').map(|(key, _)| key) == b.split_once(':').map(|(key, _)| key)
                    && (a.contains(':') || a == b)
        });
    if !compatible {
        return format!("A\n{first}\n\nB\n{second}");
    }
    let width = left
        .iter()
        .map(|line| line.width())
        .max()
        .unwrap_or(0)
        .max(1);
    let mut lines = vec![format!("A{}  B", " ".repeat(width - 1))];
    lines.extend(
        left.iter()
            .zip(right)
            .map(|(a, b)| format!("{a}{}  {b}", " ".repeat(width - a.width()))),
    );
    lines.join("\n")
}

fn read_ledger(path: &Path) -> Result<Option<String>, Box<dyn Error>> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(String::from_utf8_lossy(&bytes).into_owned())),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!("{}: {error}", path.display()).into()),
    }
}

fn usage_ledger(
    flag: Option<&Path>,
    cwd: &Path,
    configured: Option<&Path>,
    config_dir: &Path,
) -> PathBuf {
    flag.map_or_else(
        || ledger_path(configured, config_dir),
        |flag| absolute_from(flag, cwd),
    )
}

pub fn run(args: UsageArgs) -> Result<(), Box<dyn Error>> {
    let request = request_of(args.command, args.png.as_deref())?;
    let cwd = std::env::current_dir()?;
    let path = usage_ledger(
        args.ledger.as_deref(),
        &cwd,
        configured_ledger(),
        &config_dir(),
    );
    let against = match &request {
        Request::Compare(against) => against.as_deref().map(|path| absolute_from(path, &cwd)),
        Request::Standard(_) => None,
    };
    let Some(files) = comparison_files(&path, against.as_deref())? else {
        println!("No usage ledger at {}.", path.display());
        return Ok(());
    };
    let usage = &files.0;
    let filters = args.filters;
    let only = filters
        .store
        .map(|flag| {
            store_dir(Some(flag)).map(|dir| {
                resolve_recorded_store(&dir, |path| fs::canonicalize(path).ok())
                    .display()
                    .to_string()
            })
        })
        .transpose()?;
    let config = AppConfig::load()?;
    let provider = provider(ProviderId::Anthropic);
    let pricing = Pricing {
        provider: provider.as_ref(),
        overrides: &config.wire.prices,
    };
    let filter = Filter {
        since: filters.since,
        until: filters.until,
        store: only,
        harness: filters.harness,
        model: filters.model,
        ticket: filters.ticket,
        kind: filters.kind,
    };
    let view = match request {
        Request::Compare(_) => {
            println!(
                "{}",
                comparison_text(&files, &filter, &pricing, &config.tickets)
            );
            return Ok(());
        }
        Request::Standard(view) => view,
    };
    let workers = stores_to_read(usage, filter.store.as_deref())
        .iter()
        .map(|store| read_optional(&workers_log_path(Path::new(store))))
        .collect::<Result<Vec<_>, _>>()?
        .iter()
        .map(|bytes| String::from_utf8_lossy(bytes).into_owned())
        .collect::<Vec<_>>()
        .join("\n");
    let inputs = Inputs {
        usage,
        workers: &workers,
        tickets: &config.tickets,
    };
    let color = std::io::stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none();
    let mut settings = None;
    let output = choose(view, args.text, args.png, || {
        settings = detect(color);
        settings.is_some()
    })?;
    let picture = |svg: Option<String>| -> Result<Vec<u8>, Box<dyn Error>> {
        let svg = svg.ok_or("the view has no chart")?;
        Ok(rasterize_svg(&svg)?)
    };
    match output {
        Output::Png(path) => {
            fs::write(
                &path,
                picture(chart(view, &inputs, &filter, &Local, &pricing))?,
            )?;
            println!("Wrote {}", path.display());
        }
        Output::Inline => {
            let bytes = picture(chart(view, &inputs, &filter, &Local, &pricing))?;
            match settings.and_then(|s| draw_png(&bytes, s, ImageBounds::current())) {
                Some(drawn) => println!("{drawn}"),
                None => println!("{}", render(view, &inputs, &filter, &Local, &pricing)),
            }
        }
        Output::Text => println!("{}", render(view, &inputs, &filter, &Local, &pricing)),
    }
    Ok(())
}

fn resolve_recorded_store(path: &Path, canon: impl Fn(&Path) -> Option<PathBuf>) -> PathBuf {
    path.ancestors()
        .find_map(|ancestor| {
            let resolved = canon(ancestor)?;
            let tail = path.strip_prefix(ancestor).ok()?;
            Some(if tail.as_os_str().is_empty() {
                resolved
            } else {
                resolved.join(tail)
            })
        })
        .unwrap_or_else(|| path.to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fake_canon(path: &Path) -> Option<PathBuf> {
        let rest = path.strip_prefix("/tmp").ok()?;
        (rest.components().count() <= 1).then(|| Path::new("/private/tmp").join(rest))
    }

    #[test]
    fn resolve_recorded_store_canonicalizes_an_existing_path() {
        assert_eq!(
            resolve_recorded_store(Path::new("/tmp/x"), fake_canon),
            PathBuf::from("/private/tmp/x")
        );
    }

    #[test]
    fn resolve_recorded_store_of_an_existing_path_has_no_trailing_separator() {
        let resolved = resolve_recorded_store(Path::new("/tmp/x"), fake_canon);
        assert_eq!(resolved.display().to_string(), "/private/tmp/x");
    }

    #[test]
    fn resolve_recorded_store_of_a_missing_store_has_no_trailing_separator() {
        let resolved = resolve_recorded_store(Path::new("/tmp/x/store"), fake_canon);
        assert_eq!(resolved.display().to_string(), "/private/tmp/x/store");
    }

    #[test]
    fn resolve_recorded_store_matches_the_worker_recorded_form() {
        let dir = tempfile::tempdir().unwrap();
        let resolved = resolve_recorded_store(dir.path(), |q| fs::canonicalize(q).ok());
        assert_eq!(
            resolved.display().to_string(),
            ralph_server::workers::usage_store(dir.path())
        );
    }

    #[test]
    fn resolve_recorded_store_resolves_longest_existing_ancestor_of_a_missing_store() {
        assert_eq!(
            resolve_recorded_store(Path::new("/tmp/x/store"), fake_canon),
            PathBuf::from("/private/tmp/x/store")
        );
    }

    #[test]
    fn resolve_recorded_store_of_a_fully_unresolvable_path_is_unchanged() {
        assert_eq!(
            resolve_recorded_store(Path::new("/nowhere/a/b"), |_| None),
            PathBuf::from("/nowhere/a/b")
        );
    }

    #[test]
    fn resolve_recorded_store_keeps_every_missing_segment_in_order() {
        assert_eq!(
            resolve_recorded_store(Path::new("/tmp/x/a/b/c"), fake_canon),
            PathBuf::from("/private/tmp/x/a/b/c")
        );
    }

    #[test]
    fn ledger_flag_overrides_config() {
        let cwd = Path::new("/work");
        let dir = Path::new("/cfg/ralph");
        let configured = Some(Path::new("/data/configured.jsonl"));
        assert_eq!(
            usage_ledger(Some(Path::new("/tmp/flag.jsonl")), cwd, configured, dir),
            PathBuf::from("/tmp/flag.jsonl")
        );
        assert_eq!(
            usage_ledger(Some(Path::new("rel/flag.jsonl")), cwd, configured, dir),
            PathBuf::from("/work/rel/flag.jsonl")
        );
        assert_eq!(
            usage_ledger(None, cwd, configured, dir),
            PathBuf::from("/data/configured.jsonl")
        );
        assert_eq!(
            usage_ledger(None, cwd, None, dir),
            PathBuf::from("/cfg/ralph/usage.jsonl")
        );
    }

    #[test]
    fn compare_keeps_equal_run_ids_in_two_files_separate() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a.jsonl");
        let b = dir.path().join("b.jsonl");
        let row = |input| {
            format!(
                r#"{{"kind":"turn","at":"2026-11-05T10:00:00Z","run":"same","harness":"fx","model":"m","process_turn":1,"input_tokens":{input},"output_tokens":1}}"#
            )
        };
        fs::write(&a, row(2)).unwrap();
        fs::write(&b, row(12)).unwrap();
        let files = comparison_files(&a, Some(&b)).unwrap().unwrap();
        let provider = provider(ProviderId::Anthropic);
        let overrides = Default::default();
        let pricing = Pricing {
            provider: provider.as_ref(),
            overrides: &overrides,
        };
        let filter = Filter {
            harness: Some("fx".into()),
            model: Some("m".into()),
            ..Filter::default()
        };
        let text = comparison_text(&files, &filter, &pricing, &TicketKeys::default());
        assert!(
            text.starts_with("A ") && text.lines().next().unwrap().ends_with('B'),
            "{text}"
        );
        let line = text
            .lines()
            .find(|line| line.starts_with("cold process input:"))
            .unwrap();
        assert!(
            line.contains("mean 2.00") && line.contains("mean 12.00"),
            "{line}"
        );
        let none = Filter {
            model: Some("other".into()),
            ..filter
        };
        let text = comparison_text(&files, &none, &pricing, &TicketKeys::default());
        assert_eq!(text.matches("No usage recorded.").count(), 2);
        let different = (files.0.clone(), Some(String::new()));
        let fallback = comparison_text(
            &different,
            &Filter::default(),
            &pricing,
            &TicketKeys::default(),
        );
        assert!(
            fallback.starts_with("A\n") && fallback.contains("\n\nB\n"),
            "{fallback}"
        );
        let single = (files.0, None);
        assert_eq!(
            comparison_text(
                &single,
                &Filter::default(),
                &pricing,
                &TicketKeys::default()
            ),
            compare(
                &parse(&single.0, &[], &TicketKeys::default()),
                &Filter::default(),
                &pricing
            )
        );
    }

    #[test]
    fn usage_compare_rejects_missing_pair_and_png() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a");
        let b = dir.path().join("b");
        assert!(comparison_files(&a, None).unwrap().is_none());
        assert!(comparison_files(&a, Some(&b))
            .unwrap_err()
            .to_string()
            .contains(&a.display().to_string()));
        fs::write(&a, "").unwrap();
        assert!(comparison_files(&a, Some(&b))
            .err()
            .unwrap()
            .to_string()
            .contains(&b.display().to_string()));
        assert!(request_of(Some(UsageCommand::Compare { against: None }), Some(&b)).is_err());
        assert!(!b.exists());
        assert!(read_ledger(dir.path())
            .unwrap_err()
            .to_string()
            .contains(&dir.path().display().to_string()));
    }
}
