pub(crate) mod chat;
mod lan;
mod running;

use self::running::Running;
use crate::chat::session::store_dir;
use crate::cli::WebArgs;
use crate::web_tailscale::{discover, Tailnet};
use crate::web_tokens::render_tokens;
use ralph_api::TailnetNames;
use ralph_api::{
    allowed_hosts, bind, bind_hosts, cookie_name, tailnet_hosts, ApiConfig, ApiError, BindPolicy,
    Token,
};
use ralph_server::config::{config_path, AppConfig};
use ralph_server::workers::canonical_store;
use std::error::Error;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use tiny_http::Server;

pub fn run(args: WebArgs) -> Result<(), Box<dyn Error>> {
    let (store, app, tokens_css) = prepare_store(args.store)?;
    crate::signal::init_serve()?;
    let mut running = Running::start(prepare(
        store,
        app,
        tokens_css,
        args.port,
        ralph_core::chat_status::WebAccess {
            tailscale: args.tailscale,
            lan: None,
        },
    )?)?;
    let Running {
        bound,
        token,
        tailnet,
        store,
        ..
    } = &running;
    match &tailnet {
        None => println!(
            "ralph web listening on {}",
            listen_url(*bound, token.as_str())
        ),
        Some(found) => {
            println!("ralph web listening on:");
            for url in listen_urls(*bound, Some((found.ip, &found.names)), token.as_str()) {
                println!("  {url}");
            }
        }
    }
    println!("store: {}", store.display());
    running.wait()?;
    Ok(())
}

struct Prepared {
    servers: Vec<Server>,
    bound: SocketAddr,
    config: ApiConfig,
    token: Token,
    tailnet: Option<Tailnet>,
    access: ralph_core::chat_status::WebAccess,
}

fn prepare_store(store: Option<PathBuf>) -> Result<(PathBuf, AppConfig, String), Box<dyn Error>> {
    let store = store_dir(store)?;
    if !store.is_dir() {
        return Err(format!("store not found: {}", store.display()).into());
    }
    let store = canonical_store(store);
    let app = AppConfig::load_layers(&config_path(), Some(&store.join("config.toml")))?;
    let tokens_css = render_tokens(&app)?;
    Ok((store, app, tokens_css))
}

fn prepare(
    store: PathBuf,
    app: AppConfig,
    tokens_css: String,
    requested_port: Option<u16>,
    access: ralph_core::chat_status::WebAccess,
) -> Result<Prepared, Box<dyn Error>> {
    let token = Token::generate()?;
    let (port, source) = resolve_port(requested_port, app.web.port);
    let tailnet = access.tailscale.then(discover).transpose()?;
    let mut policy = match &tailnet {
        Some(found) => BindPolicy::loopback_and(IpAddr::V4(found.ip))?,
        None => BindPolicy::loopback(),
    };
    if let Some(lan) = access.lan {
        if !lan::selected(lan, &lan::addresses()?) {
            return Err(lan::Unavailable.into());
        }
        policy.add_private(lan)?;
    }
    let ip = policy
        .primary()
        .ok_or("the bind policy allows no address")?;
    let ips = std::iter::once(ip)
        .chain(tailnet.as_ref().map(|found| IpAddr::V4(found.ip)))
        .chain(access.lan.map(IpAddr::V4))
        .collect::<Vec<_>>();
    let mut attempt = 1;
    let (servers, bound) = loop {
        match bind_all(&ips, port, &policy) {
            Ok(bound) => break bound,
            Err(BindFailure::Second(..)) if should_retry_bind(source, attempt) => attempt += 1,
            Err(BindFailure::First(reason)) => {
                return Err(port_conflict_message(port, source, &reason).into())
            }
            Err(BindFailure::Second(bound_port, reason)) => {
                return Err(port_conflict_message(bound_port, source, &reason).into())
            }
            Err(BindFailure::Other(other)) => return Err(other),
        }
    };
    let mut config = api_config(store, bound, crate::version::current(), tokens_css);
    config.allowed_hosts = listener_hosts(
        tailnet.as_ref().map(|found| (found.ip, &found.names)),
        access.lan,
        bound,
    );
    Ok(Prepared {
        access,
        servers,
        bound,
        config,
        token,
        tailnet,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PortSource {
    Flag,
    Config,
    Ephemeral,
}

fn resolve_port(cli: Option<u16>, cfg: Option<u16>) -> (u16, PortSource) {
    match (cli, cfg) {
        (Some(0), _) | (None, None | Some(0)) => (0, PortSource::Ephemeral),
        (Some(port), _) => (port, PortSource::Flag),
        (None, Some(port)) => (port, PortSource::Config),
    }
}

const EPHEMERAL_BIND_ATTEMPTS: usize = 5;

fn should_retry_bind(source: PortSource, attempt: usize) -> bool {
    source == PortSource::Ephemeral && attempt < EPHEMERAL_BIND_ATTEMPTS
}

enum BindFailure {
    First(String),
    Second(u16, String),
    Other(Box<dyn Error>),
}

fn bind_all(
    ips: &[IpAddr],
    port: u16,
    policy: &BindPolicy,
) -> Result<(Vec<Server>, SocketAddr), BindFailure> {
    bind_all_with(ips, port, |address| {
        let server = bind(address, policy)?;
        let bound = server.server_addr().to_ip().ok_or(ApiError::NotIp)?;
        Ok((server, bound))
    })
}

fn bind_all_with<T>(
    ips: &[IpAddr],
    port: u16,
    mut bind_one: impl FnMut(SocketAddr) -> Result<(T, SocketAddr), ApiError>,
) -> Result<(Vec<T>, SocketAddr), BindFailure> {
    let mut servers = Vec::new();
    let mut bound = None;
    for &ip in ips {
        let address = SocketAddr::new(ip, bound.map_or(port, |addr: SocketAddr| addr.port()));
        let (server, actual) = bind_one(address).map_err(|error| match error {
            ApiError::Listen { reason, .. } => match bound {
                Some(addr) => BindFailure::Second(addr.port(), reason),
                None => BindFailure::First(reason),
            },
            other => BindFailure::Other(other.into()),
        })?;
        if bound.is_none() {
            bound = Some(actual);
        }
        servers.push(server);
    }
    Ok((
        servers,
        bound.ok_or_else(|| BindFailure::Other("the bind policy allows no address".into()))?,
    ))
}

fn port_conflict_message(port: u16, source: PortSource, reason: &str) -> String {
    let origin = match source {
        PortSource::Flag => "--port",
        PortSource::Config => "[web] port",
        PortSource::Ephemeral => "ephemeral",
    };
    format!("port {port} in use (from {origin}): {reason}")
}

fn api_config(store: PathBuf, bound: SocketAddr, version: &str, tokens_css: String) -> ApiConfig {
    ApiConfig {
        store,
        allowed_hosts: allowed_hosts(&bind_hosts(bound.ip()), bound.port()),
        version: version.to_string(),
        tokens_css,
        cookie_name: cookie_name(bound.port()),
        global_config: config_path(),
        env: |name| std::env::var(name).ok(),
    }
}

fn listener_hosts(
    tailnet: Option<(Ipv4Addr, &TailnetNames)>,
    lan: Option<Ipv4Addr>,
    bound: SocketAddr,
) -> Vec<String> {
    let mut hosts = tailnet.map_or_else(
        || allowed_hosts(&bind_hosts(bound.ip()), bound.port()),
        |(ip, names)| tailnet_hosts(ip, names, bound.port()),
    );
    if let Some(ip) = lan {
        hosts.extend(allowed_hosts(&[ip.to_string()], bound.port()));
    }
    hosts
}

fn listen_url(bound: SocketAddr, token: &str) -> String {
    format!("http://{bound}/?token={token}")
}

fn listen_urls(
    loopback: SocketAddr,
    tailnet: Option<(Ipv4Addr, &TailnetNames)>,
    token: &str,
) -> Vec<String> {
    let mut urls = vec![listen_url(loopback, token)];
    if let Some((ip, names)) = tailnet {
        urls.push(listen_url(
            SocketAddr::new(IpAddr::V4(ip), loopback.port()),
            token,
        ));
        if let Some(fqdn) = &names.fqdn {
            urls.push(format!("http://{fqdn}:{}/?token={token}", loopback.port()));
        }
    }
    urls
}

#[cfg(test)]
mod tests {
    use super::*;

    fn addr(text: &str) -> SocketAddr {
        text.parse().unwrap()
    }

    #[test]
    fn web_hosts_match_selected_listeners() {
        let names = TailnetNames {
            short: Some("box".into()),
            fqdn: Some("box.tail.ts.net".into()),
        };
        let hosts = listener_hosts(
            Some(("100.64.0.1".parse().unwrap(), &names)),
            Some("192.168.1.2".parse().unwrap()),
            addr("127.0.0.1:8080"),
        );
        for host in [
            "127.0.0.1:8080",
            "localhost:8080",
            "100.64.0.1:8080",
            "192.168.1.2:8080",
            "box:8080",
            "box.tail.ts.net:8080",
        ] {
            assert!(hosts.contains(&host.to_string()));
        }
        for host in ["192.168.1.3:8080", "0.0.0.0:8080", "box:8081"] {
            assert!(!hosts.contains(&host.to_string()));
        }
    }

    #[test]
    fn stopping_web_releases_port_and_rotates_token_on_restart() {
        let start = || {
            let policy = BindPolicy::loopback();
            let (servers, bound) = bind_all(&["127.0.0.1".parse().unwrap()], 0, &policy)
                .ok()
                .unwrap();
            Running::start(Prepared {
                servers,
                bound,
                config: api_config(PathBuf::from("/tmp"), bound, "test", String::new()),
                token: Token::generate().unwrap(),
                tailnet: None,
                access: Default::default(),
            })
            .unwrap()
        };
        let running = start();
        let address = running.bound;
        let token = running.token.as_str().to_owned();
        drop(running);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        loop {
            if std::net::TcpListener::bind(address).is_ok() {
                break;
            }
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let next = start();
        assert_ne!(token, next.token.as_str());
    }

    #[test]
    fn bind_all_rolls_back_on_third_failure() {
        let ips = ["127.0.0.1".parse().unwrap(); 3];
        let mut addresses = Vec::new();
        let listener = std::rc::Rc::new(());
        let actual = addr("127.0.0.1:4000");
        let result = bind_all_with(&ips, 0, |address| {
            addresses.push(address);
            if addresses.len() == 3 {
                return Err(ApiError::Listen {
                    addr: address,
                    reason: "injected".to_string(),
                });
            }
            Ok((listener.clone(), actual))
        });
        assert!(matches!(result, Err(BindFailure::Second(_, _))));
        assert_eq!(addresses.len(), 3);
        assert_eq!(addresses[1].port(), actual.port());
        assert_eq!(addresses[2].port(), actual.port());
        assert_eq!(std::rc::Rc::strong_count(&listener), 1);
    }

    #[test]
    fn api_config_carries_the_given_version_and_hosts() {
        let config = api_config(
            PathBuf::from("/s"),
            addr("127.0.0.1:4000"),
            "1.2.3-dev+abc",
            "css".to_string(),
        );
        assert_eq!(config.version, "1.2.3-dev+abc");
        assert_eq!(config.store, PathBuf::from("/s"));
        assert_eq!(config.tokens_css, "css");
        assert_eq!(config.cookie_name, "ralph_token_4000");
        assert_eq!(
            config.allowed_hosts,
            vec!["127.0.0.1:4000".to_string(), "localhost:4000".to_string()]
        );
    }

    #[test]
    fn api_config_follows_the_bound_ip() {
        let config = api_config(PathBuf::from("/s"), addr("[::1]:4000"), "v", String::new());
        assert_eq!(
            config.allowed_hosts,
            vec!["[::1]:4000".to_string(), "localhost:4000".to_string()]
        );
    }

    #[test]
    fn listen_url_points_at_the_shell_with_the_token() {
        assert_eq!(
            listen_url(addr("127.0.0.1:4000"), "abc"),
            "http://127.0.0.1:4000/?token=abc"
        );
    }

    #[test]
    fn listen_url_brackets_ipv6() {
        assert_eq!(
            listen_url(addr("[::1]:4000"), "abc"),
            "http://[::1]:4000/?token=abc"
        );
    }

    #[test]
    fn urls_loopback_only() {
        assert_eq!(
            listen_urls(addr("127.0.0.1:4000"), None, "t"),
            vec!["http://127.0.0.1:4000/?token=t".to_string()]
        );
    }

    #[test]
    fn urls_with_tailnet_ip_only() {
        let names = TailnetNames::default();
        assert_eq!(
            listen_urls(
                addr("127.0.0.1:4000"),
                Some((Ipv4Addr::new(100, 64, 0, 1), &names)),
                "t"
            ),
            vec![
                "http://127.0.0.1:4000/?token=t".to_string(),
                "http://100.64.0.1:4000/?token=t".to_string(),
            ]
        );
    }

    #[test]
    fn urls_with_fqdn_skip_short_name() {
        let names = TailnetNames {
            short: Some("box".to_string()),
            fqdn: Some("box.tail.ts.net".to_string()),
        };
        let urls = listen_urls(
            addr("127.0.0.1:4000"),
            Some((Ipv4Addr::new(100, 64, 0, 1), &names)),
            "t",
        );
        assert_eq!(urls.len(), 3);
        assert_eq!(urls[2], "http://box.tail.ts.net:4000/?token=t");
        assert!(urls.iter().all(|url| !url.contains("//box:")));
        assert!(urls.iter().all(|url| url.ends_with("?token=t")));
    }

    #[test]
    fn urls_short_name_alone_is_not_printed() {
        let names = TailnetNames {
            short: Some("box".to_string()),
            fqdn: None,
        };
        let urls = listen_urls(
            addr("127.0.0.1:4000"),
            Some((Ipv4Addr::new(100, 64, 0, 1), &names)),
            "t",
        );
        assert_eq!(urls.len(), 2);
    }

    #[test]
    fn resolve_port_precedence() {
        let cases = [
            (Some(80), Some(90), (80, PortSource::Flag)),
            (None, Some(90), (90, PortSource::Config)),
            (Some(0), Some(90), (0, PortSource::Ephemeral)),
            (None, None, (0, PortSource::Ephemeral)),
            (None, Some(0), (0, PortSource::Ephemeral)),
            (Some(80), None, (80, PortSource::Flag)),
        ];
        for (cli, cfg, want) in cases {
            assert_eq!(resolve_port(cli, cfg), want, "{cli:?} {cfg:?}");
        }
    }

    #[test]
    fn conflict_message_names_the_source() {
        assert_eq!(
            port_conflict_message(80, PortSource::Flag, "denied"),
            "port 80 in use (from --port): denied"
        );
        assert_eq!(
            port_conflict_message(81, PortSource::Config, "denied"),
            "port 81 in use (from [web] port): denied"
        );
    }

    #[test]
    fn ephemeral_retries_up_to_the_cap() {
        for attempt in 1..EPHEMERAL_BIND_ATTEMPTS {
            assert!(
                should_retry_bind(PortSource::Ephemeral, attempt),
                "{attempt}"
            );
        }
        assert!(!should_retry_bind(
            PortSource::Ephemeral,
            EPHEMERAL_BIND_ATTEMPTS
        ));
        assert!(!should_retry_bind(
            PortSource::Ephemeral,
            EPHEMERAL_BIND_ATTEMPTS + 1
        ));
    }

    #[test]
    fn fixed_ports_never_retry() {
        for source in [PortSource::Flag, PortSource::Config] {
            for attempt in 1..=EPHEMERAL_BIND_ATTEMPTS {
                assert!(!should_retry_bind(source, attempt), "{source:?} {attempt}");
            }
        }
    }
}
