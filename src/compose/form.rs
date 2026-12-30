//! What can be edited about a service, as the text that the user sees.

use anyhow::Result;
use anyhow::ensure;
use indexmap::IndexMap;
use serde_json::Value;
use serde_json::json;

use super::models::ComposeService;
use super::syntax::Entry;
use super::syntax::Names;
use super::traefik;
use super::traefik::Route;
use super::traefik::Routing;

/// The fields of a service that can be edited.
///
/// Everything that the user didn't change keeps the notation that it has in the file.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ServiceForm {
    pub image: String,
    pub container_name: String,
    /// Not set if the service leaves it to Docker Compose.
    pub restart: Option<String>,
    pub ports: Vec<String>,
    pub volumes: Vec<String>,
    pub environment: Vec<(String, String)>,
    /// All labels that aren't part of the route.
    pub labels: Vec<(String, String)>,
    pub networks: Vec<String>,
    /// The services that are started first.
    pub depends_on: Vec<String>,
    /// How Traefik reaches the service.
    pub route: Option<Route>,
}

impl From<&ComposeService> for ServiceForm {
    fn from(service: &ComposeService) -> Self {
        Self {
            image: service.image.clone().unwrap_or_default(),
            container_name: service.container_name.clone().unwrap_or_default(),
            restart: service.restart.clone(),
            ports: service.ports.iter().map(ToString::to_string).collect(),
            volumes: service.volumes.iter().map(ToString::to_string).collect(),
            environment: service
                .environment
                .iter()
                .map(|(key, value)| (key.clone(), value_text(value)))
                .collect(),
            labels: traefik::other_labels(&service.labels).into_iter().collect(),
            networks: service.joined_networks(),
            depends_on: service.depends_on.iter().cloned().collect(),
            route: Routing::parse(&service.labels).route().cloned(),
        }
    }
}

impl ServiceForm {
    /// Applies the form to the service that it was made from.
    pub fn apply(&self, service: &ComposeService) -> Result<ComposeService> {
        let image = non_empty(&self.image);
        ensure!(
            image.is_some() || service.image.is_none() || service.build.is_some(),
            "The service needs an image"
        );
        for port in &self.ports {
            let (_, container) = split_port(port);
            ensure!(!container.is_empty(), "A port has no container port");
        }
        for volume in &self.volumes {
            let (host, container, _) = split_volume(volume);
            ensure!(
                !container.is_empty(),
                "The volume “{host}” has no container path"
            );
        }

        let environment = unique("variable", &self.environment)?
            .into_iter()
            .map(|(key, text)| {
                // This also keeps variables without a value, which are taken from the shell.
                let value = match service.environment.get(key) {
                    Some(value) if value_text(value) == text => value.clone(),
                    _ => Value::String(text.to_owned()),
                };
                (key.to_owned(), value)
            })
            .collect();
        let labels = unique("label", &self.labels)?
            .into_iter()
            .map(|(key, value)| (key.to_owned(), value.to_owned()))
            .collect();
        let labels = traefik::apply(self.route.as_ref(), labels, &service.labels, &service.name)?;

        let mut result = ComposeService {
            image,
            container_name: non_empty(&self.container_name),
            restart: self.restart.clone(),
            ports: entries(&self.ports, &service.ports),
            volumes: entries(&self.volumes, &service.volumes),
            environment,
            labels,
            depends_on: depends_on(&self.depends_on, &service.depends_on),
            ..service.clone()
        };
        result.set_joined_networks(&self.networks);
        Ok(result)
    }
}

/// Splits a port in short notation into its host and container part.
pub fn split_port(spec: &str) -> (&str, &str) {
    match separators(spec).last() {
        Some(i) => (&spec[..*i], &spec[i + 1..]),
        None => ("", spec),
    }
}

pub fn join_port(host: &str, container: &str) -> String {
    match host {
        "" => container.to_owned(),
        host => format!("{host}:{container}"),
    }
}

/// Splits a volume in short notation into its host path or name, its container path and its options.
pub fn split_volume(spec: &str) -> (&str, &str, &str) {
    match separators(spec)[..] {
        [] => ("", spec, ""),
        [i] => (&spec[..i], &spec[i + 1..], ""),
        [i, j, ..] => (&spec[..i], &spec[i + 1..j], &spec[j + 1..]),
    }
}

pub fn join_volume(host: &str, container: &str, options: &str) -> String {
    match (host, options) {
        ("", _) => container.to_owned(),
        (host, "") => format!("{host}:{container}"),
        (host, options) => format!("{host}:{container}:{options}"),
    }
}

/// The colons that aren't part of a variable such as `${PORT:-80}`.
fn separators(spec: &str) -> Vec<usize> {
    let mut depth = 0;
    let mut previous = ' ';
    let mut separators = Vec::new();
    for (i, c) in spec.char_indices() {
        match c {
            '{' if previous == '$' => depth += 1,
            '}' if depth > 0 => depth -= 1,
            ':' if depth == 0 => separators.push(i),
            _ => {}
        }
        previous = c;
    }
    separators
}

/// Takes over the original entries that are still there, because they may be in long notation.
fn entries(specs: &[String], original: &[Entry]) -> Vec<Entry> {
    let mut original: Vec<_> = original.iter().collect();
    specs
        .iter()
        .map(
            |spec| match original.iter().position(|e| e.to_string() == *spec) {
                Some(i) => original.remove(i).clone(),
                None => Entry::Short(spec.clone()),
            },
        )
        .collect()
}

fn depends_on(names: &[String], original: &Names) -> Names {
    match original.with_names(names) {
        // Other than for networks, the options aren't optional.
        Names::Map(names) => Names::Map(
            names
                .into_iter()
                .map(|(name, options)| match options {
                    Value::Null => (name, json!({ "condition": "service_started" })),
                    options => (name, options),
                })
                .collect(),
        ),
        names => names,
    }
}

fn unique<'a>(kind: &str, pairs: &'a [(String, String)]) -> Result<IndexMap<&'a str, &'a str>> {
    let mut map = IndexMap::new();
    for (key, value) in pairs {
        ensure!(
            !key.is_empty(),
            "The {kind} with the value “{value}” has no key"
        );
        ensure!(
            map.insert(key.as_str(), value.as_str()).is_none(),
            "The {kind} “{key}” is there more than once"
        );
    }
    Ok(map)
}

fn non_empty(text: &str) -> Option<String> {
    Some(text.trim())
        .filter(|text| !text.is_empty())
        .map(str::to_owned)
}

fn value_text(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::String(value) => value.clone(),
        value => value.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compose::yaml_io::parse_compose_string;

    fn service() -> ComposeService {
        let yaml = r#"
services:
  web:
    image: nginx
    ports:
      - 9000
      - "127.0.0.1:8080:80/udp"
      - { target: 53, published: "5353", protocol: udp, mode: host }
    volumes:
      - ./data:/data:ro
      - { type: bind, source: ./a, target: /a, read_only: true }
    environment: { NUMBER: 1, FROM_SHELL: , TEXT: a }
    labels:
      traefik.http.routers.own.rule: Host(`a.b`)
      a: b
    networks: { proxy: { aliases: [x] } }
    healthcheck: { test: x }
"#;
        let mut compose = parse_compose_string(yaml).unwrap();
        compose.services.shift_remove("web").unwrap()
    }

    fn yaml(service: &ComposeService) -> serde_yaml::Value {
        serde_yaml::to_value(service).unwrap()
    }

    #[test]
    fn test_unchanged_form_changes_nothing() {
        let service = service();
        assert_eq!(service.restart, None);
        let form = ServiceForm::from(&service);
        assert_eq!(yaml(&form.apply(&service).unwrap()), yaml(&service));
    }

    #[test]
    fn test_changes_keep_the_other_values() {
        let service = service();
        let mut form = ServiceForm::from(&service);
        form.ports[0] = "81:80".to_owned();
        form.volumes.remove(0);
        form.environment[2].1 = "b".to_owned();
        form.container_name = " www ".to_owned();
        form.restart = Some("no".to_owned());
        form.networks.push("other".to_owned());
        form.route.as_mut().unwrap().host = "c.d".to_owned();

        let result = form.apply(&service).unwrap();
        let mut expected = service.clone();
        expected.ports[0] = Entry::Short("81:80".to_owned());
        expected.volumes.remove(0);
        expected.add_env("TEXT", "b");
        expected.container_name = Some("www".to_owned());
        expected.restart = Some("no".to_owned());
        expected.networks = expected
            .networks
            .with_names(&["proxy".to_owned(), "other".to_owned()]);
        expected.add_label("traefik.http.routers.own.rule", "Host(`c.d`)");
        expected.add_label("traefik.enable", "true");
        assert_eq!(yaml(&result), yaml(&expected));
    }

    #[test]
    fn test_depends_on() {
        let healthy = json!({ "condition": "service_healthy" });
        let started = json!({ "condition": "service_started" });
        let names = |names: &[&str]| -> Vec<String> { names.iter().map(|n| (*n).into()).collect() };
        for (original, expected) in [
            (
                Names::List(names(&["a", "b"])),
                Names::List(names(&["b", "c"])),
            ),
            (
                Names::Map([("a".into(), started.clone()), ("b".into(), healthy.clone())].into()),
                Names::Map([("b".into(), healthy), ("c".into(), started)].into()),
            ),
        ] {
            let mut service = service();
            service.depends_on = original;
            let mut form = ServiceForm::from(&service);
            assert_eq!(form.depends_on, ["a", "b"]);
            form.depends_on = names(&["c", "b"]);
            assert_eq!(form.apply(&service).unwrap().depends_on, expected);
        }
    }

    #[test]
    fn test_invalid_forms() {
        let service = service();
        let form = ServiceForm::from(&service);
        let pair = |key: &str| (key.to_owned(), "x".to_owned());

        for change in [
            (|form, _| form.image.clear()) as fn(&mut ServiceForm, _),
            |form, _| form.ports.push("80:".to_owned()),
            |form, _| form.volumes.push("./x:".to_owned()),
            |form, pair: &dyn Fn(&str) -> (String, String)| form.environment.push(pair("TEXT")),
            |form, pair| form.labels.push(pair("")),
        ] {
            let mut form = form.clone();
            change(&mut form, &pair);
            assert!(form.apply(&service).is_err());
        }
    }

    #[test]
    fn test_split_and_join() {
        for (spec, host, container) in [
            ("80", "", "80"),
            ("8080:80/udp", "8080", "80/udp"),
            ("127.0.0.1:8080:80", "127.0.0.1:8080", "80"),
            ("80:${PORT:-80}", "80", "${PORT:-80}"),
        ] {
            assert_eq!(split_port(spec), (host, container));
            assert_eq!(join_port(host, container), spec);
        }
        for (spec, host, container, options) in [
            ("/data", "", "/data", ""),
            ("./a:/a", "./a", "/a", ""),
            ("${DIR:-./a}:/a:ro,z", "${DIR:-./a}", "/a", "ro,z"),
        ] {
            assert_eq!(split_volume(spec), (host, container, options));
            assert_eq!(join_volume(host, container, options), spec);
        }
    }
}
