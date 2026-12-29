//! Reads and writes the labels that make Traefik route requests to a service.
//!
//! See <https://doc.traefik.io/traefik/reference/routing-configuration/other-providers/docker/>.

use std::collections::BTreeSet;

use anyhow::Result;
use anyhow::ensure;
use indexmap::IndexMap;
use serde_json::Value;

use super::form;
use super::models::ComposeService;
use super::models::DEFAULT_NETWORK;
use super::plan::PlanState;

type Labels = IndexMap<String, String>;

/// How Traefik reaches a service: one HTTP router for one host name.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Route {
    pub host: String,
    /// The port in the container. If it is empty, Traefik uses the first one that is exposed.
    pub port: String,
    /// Names of entry points, separated by commas. If it is empty, Traefik uses its default ones.
    pub entry_points: String,
    pub tls: bool,
    pub cert_resolver: String,
    /// The name that the network has in Docker. If it isn't set, Traefik picks one itself.
    pub network: Option<String>,
}

/// What the labels of a service tell Traefik.
#[derive(Debug, Clone, PartialEq)]
pub enum Routing {
    None,
    Simple(Route),
    /// There is more to it than a `Route` can hold.
    Custom,
}

/// The labels that a `Route` is made of. Traefik ignores the case of their keys.
struct Keys {
    enable: String,
    network: String,
    rule: String,
    entry_points: String,
    tls: String,
    cert_resolver: String,
    port: String,
}

impl Keys {
    fn new(labels: &Labels, service_name: &str) -> Self {
        // Dots separate the parts of a label.
        let name = service_name.replace('.', "-");
        let router = names(labels, "routers").pop_first().unwrap_or(name);
        let service = names(labels, "services")
            .pop_first()
            .unwrap_or_else(|| router.clone());

        let key = |key: String| {
            labels
                .keys()
                .find(|label| label.eq_ignore_ascii_case(&key))
                .cloned()
                .unwrap_or(key)
        };
        let router = |option| key(format!("traefik.http.routers.{router}.{option}"));
        Self {
            enable: key("traefik.enable".to_owned()),
            network: key("traefik.docker.network".to_owned()),
            rule: router("rule"),
            entry_points: router("entrypoints"),
            tls: router("tls"),
            cert_resolver: router("tls.certresolver"),
            port: key(format!(
                "traefik.http.services.{service}.loadbalancer.server.port"
            )),
        }
    }

    fn contains(&self, key: &str) -> bool {
        [
            &self.enable,
            &self.network,
            &self.rule,
            &self.entry_points,
            &self.tls,
            &self.cert_resolver,
            &self.port,
        ]
        .iter()
        .any(|own| *own == key)
    }
}

impl Routing {
    pub fn parse(labels: &Labels) -> Self {
        let keys = Keys::new(labels, "");
        let mut others = labels
            .keys()
            .filter(|key| is_traefik(key) && **key != keys.enable && **key != keys.network)
            .peekable();
        if others.peek().is_none() {
            return Self::None;
        }

        let get = |key: &str| labels.get(key).cloned().unwrap_or_default();
        let host = labels
            .get(&keys.rule)
            .and_then(|rule| rule.trim().strip_prefix("Host(`")?.strip_suffix("`)"))
            .filter(|host| !host.contains('`'));

        match host {
            Some(host)
                if others.all(|key| starts_with(key, "traefik.http."))
                    && names(labels, "routers").len() == 1
                    && names(labels, "services").len() <= 1
                    && !get(&keys.enable).eq_ignore_ascii_case("false") =>
            {
                // Any option of TLS turns it on.
                let prefix = format!("{}.", keys.tls);
                let tls = get(&keys.tls);
                Self::Simple(Route {
                    host: host.to_owned(),
                    port: get(&keys.port),
                    entry_points: get(&keys.entry_points),
                    tls: tls.eq_ignore_ascii_case("true")
                        || labels.keys().any(|key| starts_with(key, &prefix)),
                    cert_resolver: get(&keys.cert_resolver),
                    network: labels.get(&keys.network).cloned(),
                })
            }
            _ => Self::Custom,
        }
    }

    pub fn route(&self) -> Option<&Route> {
        match self {
            Self::Simple(route) => Some(route),
            _ => None,
        }
    }
}

/// The labels that aren't part of the route, such as those for middlewares.
pub fn other_labels(labels: &Labels) -> Labels {
    if Routing::parse(labels).route().is_none() {
        return labels.clone();
    }
    let keys = Keys::new(labels, "");
    labels
        .iter()
        .filter(|(key, _)| !keys.contains(key))
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect()
}

/// Adds the labels for the route to the other ones. The original labels say how they are named.
///
/// Labels that don't have to change are kept as they are.
pub fn apply(
    route: Option<&Route>,
    others: Labels,
    original: &Labels,
    service_name: &str,
) -> Result<Labels> {
    let routing = Routing::parse(original);
    let keys = Keys::new(original, service_name);
    let mut labels = others;

    let own = if route == routing.route() {
        // This also covers custom routing, which is only in the other labels.
        original
            .iter()
            .filter(|(key, _)| routing.route().is_some() && keys.contains(key))
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect()
    } else if let Some(route) = route {
        ensure!(
            routing != Routing::Custom,
            "The service has Traefik labels of its own"
        );
        route.check()?;
        if !route.tls {
            let prefix = format!("{}.", keys.tls);
            labels.retain(|key, _| !starts_with(key, &prefix));
        }
        route.labels(keys)
    } else {
        // What is left would still publish the service, but under a name that Traefik makes up.
        labels.retain(|key, _| !is_traefik(key) || !original.contains_key(key));
        Labels::new()
    };

    for (key, value) in own {
        ensure!(
            !labels.contains_key(&key),
            "The label “{key}” is already set by the Traefik options"
        );
        labels.insert(key, value);
    }
    labels.sort_by(|a, _, b, _| {
        let position = |key| original.get_index_of(key).unwrap_or(usize::MAX);
        position(a).cmp(&position(b))
    });
    Ok(labels)
}

impl Route {
    fn check(&self) -> Result<()> {
        ensure!(!self.host.is_empty(), "Traefik needs a host name");
        ensure!(
            !self.host.contains(|c: char| c.is_whitespace() || c == '`'),
            "“{}” isn't a host name",
            self.host
        );
        ensure!(
            self.port.contains('$') || self.port.is_empty() || self.port.parse::<u16>().is_ok(),
            "“{}” isn't a port",
            self.port
        );
        Ok(())
    }

    fn labels(&self, keys: Keys) -> Labels {
        let non_empty = |text: &String| Some(text.clone()).filter(|text| !text.is_empty());
        [
            (keys.enable, Some("true".to_owned())),
            (keys.network, self.network.clone()),
            (keys.rule, Some(format!("Host(`{}`)", self.host))),
            (keys.entry_points, non_empty(&self.entry_points)),
            (keys.tls, self.tls.then(|| "true".to_owned())),
            (
                keys.cert_resolver,
                non_empty(&self.cert_resolver).filter(|_| self.tls),
            ),
            (keys.port, non_empty(&self.port)),
        ]
        .into_iter()
        .filter_map(|(key, value)| Some((key, value?)))
        .collect()
    }

    /// A route for a service that has none, based on what the rest of the stack uses.
    ///
    /// `is_project` says whether all services belong to the same project and so share the default
    /// network.
    pub fn suggest(plan: &PlanState, name: &str, ports: &[String], is_project: bool) -> Self {
        let mut route = plan
            .working
            .services
            .iter()
            .filter(|(other, _)| *other != name)
            .find_map(|(_, service)| Routing::parse(&service.labels).route().cloned())
            .map(|route| Self {
                host: match route.host.split_once('.') {
                    Some((_, domain)) if !name.is_empty() => format!("{name}.{domain}"),
                    _ => String::new(),
                },
                ..route
            })
            .unwrap_or_else(|| {
                traefik_service(plan)
                    .map(|(_, traefik)| Self::from_arguments(traefik))
                    .unwrap_or_default()
            });

        route.port = ports
            .first()
            .map(|port| form::split_port(port).1)
            .and_then(|port| port.split('/').next())
            .unwrap_or_default()
            .to_owned();
        if route.network.is_none() {
            route.network = plan
                .suggested_network(is_project)
                .map(|network| plan.docker_network_name(&network));
        }
        route
    }

    /// Finds the entry points and certificate resolvers in the arguments of Traefik.
    fn from_arguments(traefik: &ComposeService) -> Self {
        let arguments: Vec<&str> = match &traefik.command {
            Some(Value::String(command)) => command.split_whitespace().collect(),
            Some(Value::Array(command)) => command.iter().filter_map(Value::as_str).collect(),
            _ => Vec::new(),
        };
        let arguments: Vec<_> = arguments
            .into_iter()
            .filter_map(|argument| argument.trim_start_matches('-').split_once('='))
            .collect();
        let name = |prefix: &str, accept: &dyn Fn(&str, &str) -> bool| {
            arguments.iter().find_map(|(key, value)| {
                let rest = key.get(prefix.len()..)?;
                let (name, option) = rest.split_once('.')?;
                (starts_with(key, prefix) && accept(option, value)).then(|| name.to_owned())
            })
        };
        let entry_point = |port: &str| {
            name("entrypoints.", &|option, value| {
                option.eq_ignore_ascii_case("address")
                    && value.split('/').next().is_some_and(|v| v.ends_with(port))
            })
        };

        let secure = entry_point(":443");
        Self {
            tls: secure.is_some(),
            cert_resolver: secure
                .as_ref()
                .and_then(|_| name("certificatesresolvers.", &|_, _| true))
                .unwrap_or_default(),
            entry_points: secure.or_else(|| entry_point(":80")).unwrap_or_default(),
            ..Default::default()
        }
    }
}

/// The service of the stack that runs Traefik.
pub fn traefik_service(plan: &PlanState) -> Option<(&String, &ComposeService)> {
    plan.working.services.iter().find(|(_, service)| {
        service
            .image
            .as_deref()
            .and_then(|image| image.rsplit('/').next())
            .and_then(|image| image.split([':', '@']).next())
            == Some("traefik")
    })
}

impl PlanState {
    /// The network over which Traefik most likely reaches the services.
    fn suggested_network(&self, is_project: bool) -> Option<String> {
        let shared = |name: &String| name != DEFAULT_NETWORK;
        match traefik_service(self) {
            Some((_, traefik)) => {
                traefik
                    .joined_networks()
                    .into_iter()
                    .find(shared)
                    .or_else(|| {
                        (is_project && traefik.can_join_networks())
                            .then(|| DEFAULT_NETWORK.to_owned())
                    })
            }
            // It runs elsewhere, so only a network from outside can connect it.
            None => self
                .working
                .networks
                .iter()
                .find(|(_, network)| network.is_external())
                .map(|(name, _)| name.clone()),
        }
    }

    /// Whether the labels of the service tell Traefik to use the network.
    pub fn is_route_network(&self, service: &str, network: &str) -> bool {
        self.get_service(service).is_some_and(|service| {
            Routing::parse(&service.labels)
                .route()
                .and_then(|route| route.network.as_ref())
                .is_some_and(|name| *name == self.docker_network_name(network))
        })
    }

    /// Makes sure that the stack's own Traefik is in the network.
    ///
    /// Returns the name of its service if it had to be added.
    pub fn connect_traefik(&mut self, network: &str) -> Option<String> {
        let (name, traefik) = traefik_service(self)?;
        if !traefik.can_join_networks() || traefik.joined_networks().iter().any(|n| n == network) {
            return None;
        }
        let name = name.clone();
        self.connect(&name, network);
        Some(name)
    }
}

fn is_traefik(key: &str) -> bool {
    starts_with(key, "traefik.")
}

fn starts_with(key: &str, prefix: &str) -> bool {
    key.get(..prefix.len())
        .is_some_and(|start| start.eq_ignore_ascii_case(prefix))
}

/// The names of the HTTP routers or services in the labels.
fn names(labels: &Labels, kind: &str) -> BTreeSet<String> {
    let prefix = format!("traefik.http.{kind}.");
    labels
        .keys()
        .filter(|key| starts_with(key, &prefix))
        .filter_map(|key| key[prefix.len()..].split('.').next())
        .map(str::to_lowercase)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compose::models::Network;
    use crate::compose::models::Stack;
    use crate::compose::models::StackLayout;
    use crate::compose::syntax::Names;

    fn labels(pairs: &[(&str, &str)]) -> Labels {
        pairs
            .iter()
            .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
            .collect()
    }

    fn route() -> Route {
        Route {
            host: "web.example.com".to_owned(),
            port: "80".to_owned(),
            entry_points: "websecure".to_owned(),
            tls: true,
            cert_resolver: "le".to_owned(),
            network: Some("proxy".to_owned()),
        }
    }

    fn plan(services: Vec<ComposeService>, networks: Vec<Network>) -> PlanState {
        PlanState::from_stack(&Stack {
            name: "test".to_owned(),
            root_path: "/tmp/test".into(),
            layout: StackLayout::Modular,
            services,
            networks,
            error: None,
        })
    }

    #[test]
    fn test_new_route() {
        let labels = apply(
            Some(&route()),
            labels(&[("a", "b")]),
            &labels(&[("a", "b")]),
            "my.web",
        )
        .unwrap();
        let expected = [
            ("a", "b"),
            ("traefik.enable", "true"),
            ("traefik.docker.network", "proxy"),
            (
                "traefik.http.routers.my-web.rule",
                "Host(`web.example.com`)",
            ),
            ("traefik.http.routers.my-web.entrypoints", "websecure"),
            ("traefik.http.routers.my-web.tls", "true"),
            ("traefik.http.routers.my-web.tls.certresolver", "le"),
            (
                "traefik.http.services.my-web.loadbalancer.server.port",
                "80",
            ),
        ];
        let actual: Vec<_> = labels
            .iter()
            .map(|(key, value)| (key.as_str(), value.as_str()))
            .collect();
        assert_eq!(actual, expected);
        assert_eq!(Routing::parse(&labels), Routing::Simple(route()));
        assert_eq!(other_labels(&labels).len(), 1);
    }

    #[test]
    fn test_changes_keep_names_and_other_labels() {
        let original = labels(&[
            ("traefik.http.routers.Own.entryPoints", "web"),
            ("traefik.http.routers.Own.rule", "Host(`a.b`)"),
            ("traefik.http.routers.Own.middlewares", "auth"),
            ("z", ""),
        ]);
        let routing = Routing::parse(&original);
        let mut route = routing.route().unwrap().clone();
        let others = other_labels(&original);
        assert_eq!(
            others.keys().collect::<Vec<_>>(),
            ["traefik.http.routers.Own.middlewares", "z"]
        );

        // Nothing is added if the route stays.
        let same = apply(Some(&route), others.clone(), &original, "web").unwrap();
        assert!(same.iter().eq(original.iter()));

        route.entry_points = "other".to_owned();
        let changed = apply(Some(&route), others.clone(), &original, "web").unwrap();
        assert_eq!(changed["traefik.http.routers.Own.entryPoints"], "other");
        assert_eq!(changed["traefik.enable"], "true");
        assert_eq!(changed.len(), original.len() + 1);

        let removed = apply(None, others, &original, "web").unwrap();
        assert_eq!(removed, labels(&[("z", "")]));
    }

    #[test]
    fn test_tls_options_are_removed_with_tls() {
        let original = labels(&[
            ("traefik.http.routers.a.rule", "Host(`a`)"),
            ("traefik.http.routers.a.tls.options", "x"),
        ]);
        let mut route = Routing::parse(&original).route().unwrap().clone();
        assert!(route.tls);
        route.tls = false;
        let labels = apply(Some(&route), other_labels(&original), &original, "a").unwrap();
        assert!(!labels.keys().any(|key| key.contains("tls")));
    }

    #[test]
    fn test_other_routing_is_left_alone() {
        assert_eq!(
            Routing::parse(&labels(&[("traefik.enable", "false"), ("a", "b")])),
            Routing::None
        );
        for custom in [
            vec![("traefik.http.routers.a.rule", "Host(`a`) && Path(`/b`)")],
            vec![("traefik.http.routers.a.rule", "Host(`a`) || Host(`b`)")],
            vec![
                ("traefik.http.routers.a.rule", "Host(`a`)"),
                ("traefik.http.routers.b.rule", "Host(`b`)"),
            ],
            vec![
                ("traefik.enable", "false"),
                ("traefik.http.routers.a.rule", "Host(`a`)"),
            ],
            vec![("traefik.tcp.routers.a.rule", "HostSNI(`*`)")],
        ] {
            let custom = labels(&custom);
            assert_eq!(Routing::parse(&custom), Routing::Custom);
            assert_eq!(other_labels(&custom), custom);
            assert_eq!(apply(None, custom.clone(), &custom, "a").unwrap(), custom);
            assert!(apply(Some(&route()), custom.clone(), &custom, "a").is_err());
        }
    }

    #[test]
    fn test_invalid_routes() {
        let empty = Labels::new();
        for (host, port) in [("", "80"), ("a b", "80"), ("a`", "80"), ("a", "http")] {
            let route = Route {
                host: host.to_owned(),
                port: port.to_owned(),
                ..route()
            };
            assert!(apply(Some(&route), empty.clone(), &empty, "a").is_err());
        }
        // The same label can't be entered by hand.
        let others = labels(&[("traefik.enable", "true")]);
        assert!(apply(Some(&route()), others, &empty, "a").is_err());
    }

    #[test]
    fn test_suggestions() {
        let mut traefik = ComposeService::new("proxy", "docker.io/library/traefik:v3");
        traefik.command = Some(serde_json::json!([
            "--entryPoints.web.address=:80",
            "--entryPoints.websecure.address=:443/tcp",
            "--certificatesResolvers.le.acme.email=me",
        ]));
        let mut plan = plan(
            vec![
                traefik,
                ComposeService::new("web", "x"),
                ComposeService::new("db", "x"),
            ],
            vec![Network::new("proxy")],
        );
        let ports = ["127.0.0.1:8080:80/tcp".to_owned()];

        // From Traefik itself
        let suggested = Route::suggest(&plan, "web", &ports, true);
        assert_eq!(
            suggested,
            Route {
                host: String::new(),
                network: Some("${COMPOSE_PROJECT_NAME}_default".to_owned()),
                ..route()
            }
        );
        assert_eq!(Route::suggest(&plan, "web", &ports, false).network, None);

        plan.get_service_mut("proxy").unwrap().networks = Names::List(vec!["proxy".to_owned()]);
        let suggested = Route::suggest(&plan, "web", &[], true);
        assert_eq!(
            suggested.network.as_deref(),
            Some("${COMPOSE_PROJECT_NAME}_proxy")
        );

        assert!(!plan.is_route_network("web", "proxy"));
        let network = plan.docker_network_name("proxy");
        plan.get_service_mut("web").unwrap().labels.extend(labels(&[
            ("traefik.docker.network", &network),
            ("traefik.http.routers.web.rule", "Host(`a`)"),
        ]));
        assert!(plan.is_route_network("web", "proxy"));

        // From another service
        plan.get_service_mut("web").unwrap().labels =
            apply(Some(&route()), Labels::new(), &Labels::new(), "web").unwrap();
        assert_eq!(
            Route::suggest(&plan, "db", &ports, true),
            Route {
                host: "db.example.com".to_owned(),
                ..route()
            }
        );
    }

    #[test]
    fn test_connect_traefik() {
        let mut plan = plan(
            vec![
                ComposeService::new("proxy", "traefik"),
                ComposeService::new("web", "x"),
            ],
            vec![],
        );
        assert_eq!(plan.connect_traefik("default"), None);
        assert_eq!(plan.connect_traefik("shared").as_deref(), Some("proxy"));
        assert_eq!(plan.connect_traefik("shared"), None);
        assert_eq!(plan.members("shared"), ["proxy"]);
        // It still reaches the services that it reached before.
        assert_eq!(plan.members("default"), ["proxy", "web"]);
    }
}
