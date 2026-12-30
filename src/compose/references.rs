//! The places where a service names another service of the stack.

use std::path::Path;

use serde_json::Value;

use super::models::ComposeService;
use super::syntax::Names;

/// Lets everything in `service` that refers to the service `old` refer to `new` instead.
///
/// `old_file` is the compose file of the service that is meant. Returns whether there was
/// anything to change.
pub fn rename(service: &mut ComposeService, old: &str, new: &str, old_file: Option<&Path>) -> bool {
    let mut changed = rename_in_names(&mut service.depends_on, old, new);

    let prefixed =
        |text: &str| (text.strip_prefix("service:") == Some(old)).then(|| format!("service:{new}"));
    // `name:alias` or `name:ro`
    let with_option = |text: &str| match text.split_once(':') {
        Some((name, option)) if name == old => Some(format!("{new}:{option}")),
        None if text == old => Some(new.to_owned()),
        _ => None,
    };
    let exact = |text: &str| (text == old).then(|| new.to_owned());

    for (key, value) in &mut service.extras {
        changed |= match key.as_str() {
            "network_mode" | "ipc" | "pid" => replace(value, &prefixed),
            "links" | "volumes_from" => replace_items(value, &with_option),
            "extends" => match value {
                Value::Object(extends) => {
                    let is_same_file = match extends.get("file").and_then(Value::as_str) {
                        Some(file) => is_same_file(service.compose_file.as_deref(), file, old_file),
                        None => true,
                    };
                    is_same_file
                        && extends
                            .get_mut("service")
                            .is_some_and(|name| replace(name, &exact))
                }
                name => replace(name, &exact),
            },
            _ => false,
        };
    }

    if let Some(contexts) = service
        .build
        .as_mut()
        .and_then(|build| build.get_mut("additional_contexts"))
    {
        changed |= match contexts {
            Value::Object(contexts) => contexts.values_mut().fold(false, |changed, context| {
                replace(context, &prefixed) || changed
            }),
            contexts => replace_items(contexts, &|text| {
                let (name, context) = text.split_once('=')?;
                Some(format!("{name}={}", prefixed(context)?))
            }),
        };
    }
    changed
}

/// Whether Docker Compose needs the service `name` for this one.
pub fn refers_to(service: &ComposeService, name: &str, file: Option<&Path>) -> bool {
    rename(&mut service.clone(), name, "", file)
}

/// The services that Docker Compose starts before this one.
pub fn start_dependencies(service: &ComposeService) -> Vec<&str> {
    let extra = |key: &str| service.extras.get(key);
    let shared = ["network_mode", "ipc", "pid"]
        .into_iter()
        .filter_map(extra)
        .filter_map(|mode| mode.as_str()?.strip_prefix("service:"));
    let listed = ["links", "volumes_from"]
        .into_iter()
        .filter_map(extra)
        .filter_map(Value::as_array)
        .flatten()
        .filter_map(|item| item.as_str()?.split(':').next());
    service
        .depends_on
        .iter()
        .map(String::as_str)
        .chain(shared)
        .chain(listed)
        .collect()
}

/// Whether the settings of a service have the name of another one in them, for example as the host
/// name in `postgres://db:5432`.
///
/// This is a guess, because the word may also stand for something else.
pub fn mentions(service: &ComposeService, name: &str) -> bool {
    let is_part = |c: char| c.is_alphanumeric() || matches!(c, '_' | '-' | '.');
    let in_text = |text: &str| {
        text.match_indices(name).any(|(start, _)| {
            !text[..start].ends_with(is_part) && !text[start + name.len()..].starts_with(is_part)
        })
    };
    service.environment.values().any(|v| any_text(v, &in_text))
        || [&service.command, &service.entrypoint]
            .into_iter()
            .flatten()
            .chain(service.extras.get("healthcheck"))
            .any(|value| any_text(value, &in_text))
}

fn any_text(value: &Value, f: &dyn Fn(&str) -> bool) -> bool {
    match value {
        Value::String(text) => f(text),
        Value::Array(items) => items.iter().any(|item| any_text(item, f)),
        Value::Object(map) => map.values().any(|item| any_text(item, f)),
        _ => false,
    }
}

fn is_same_file(from: Option<&Path>, path: &str, file: Option<&Path>) -> bool {
    let resolve = |path: &Path| path.canonicalize().ok();
    from.and_then(Path::parent)
        .and_then(|dir| resolve(&dir.join(path)))
        .is_some_and(|path| file.and_then(resolve) == Some(path))
}

fn rename_in_names(names: &mut Names, old: &str, new: &str) -> bool {
    if !names.iter().any(|name| name == old) {
        return false;
    }
    let rename = |name: String| if name == old { new.to_owned() } else { name };
    *names = match std::mem::take(names) {
        Names::List(names) => Names::List(names.into_iter().map(rename).collect()),
        Names::Map(names) => Names::Map(
            names
                .into_iter()
                .map(|(name, options)| (rename(name), options))
                .collect(),
        ),
    };
    true
}

fn replace(value: &mut Value, f: &dyn Fn(&str) -> Option<String>) -> bool {
    match value.as_str().and_then(f) {
        Some(text) => {
            *value = Value::String(text);
            true
        }
        None => false,
    }
}

fn replace_items(value: &mut Value, f: &dyn Fn(&str) -> Option<String>) -> bool {
    let Value::Array(items) = value else {
        return false;
    };
    items
        .iter_mut()
        .fold(false, |changed, item| replace(item, f) || changed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compose::yaml_io::parse_compose_string;

    fn service(yaml: &str) -> ComposeService {
        let text = format!("services: {{ web: {yaml} }}");
        let mut compose = parse_compose_string(&text).unwrap();
        compose.services.shift_remove("web").unwrap()
    }

    #[test]
    fn test_all_references() {
        for (before, after) in [
            ("{ depends_on: [a, db, c] }", "{ depends_on: [a, pg, c] }"),
            (
                "{ depends_on: { db: { condition: service_healthy }, c: { restart: true } } }",
                "{ depends_on: { pg: { condition: service_healthy }, c: { restart: true } } }",
            ),
            (
                "{ network_mode: 'service:db' }",
                "{ network_mode: 'service:pg' }",
            ),
            ("{ pid: 'service:db' }", "{ pid: 'service:pg' }"),
            ("{ ipc: 'service:db' }", "{ ipc: 'service:pg' }"),
            (
                "{ links: [db, 'db:sql', 'x:db'] }",
                "{ links: [pg, 'pg:sql', 'x:db'] }",
            ),
            (
                "{ volumes_from: ['db:ro', 'container:db'] }",
                "{ volumes_from: ['pg:ro', 'container:db'] }",
            ),
            ("{ extends: db }", "{ extends: pg }"),
            (
                "{ extends: { service: db } }",
                "{ extends: { service: pg } }",
            ),
            (
                "{ build: { additional_contexts: { x: 'service:db', y: db } } }",
                "{ build: { additional_contexts: { x: 'service:pg', y: db } } }",
            ),
            (
                "{ build: { additional_contexts: ['x=service:db', 'y=db'] } }",
                "{ build: { additional_contexts: ['x=service:pg', 'y=db'] } }",
            ),
        ] {
            let mut actual = service(before);
            assert!(refers_to(&actual, "db", None), "{before}");
            assert!(rename(&mut actual, "db", "pg", None));
            assert_eq!(
                serde_yaml::to_value(&actual).unwrap(),
                serde_yaml::to_value(service(after)).unwrap()
            );
        }
    }

    #[test]
    fn test_other_uses_of_the_name_stay() {
        for yaml in [
            "{ depends_on: [db2] }",
            "{ image: db, network_mode: 'container:db', networks: [db], volumes: ['db:/db'] }",
            "{ extends: { service: db, file: other.yml } }",
        ] {
            assert!(!refers_to(&service(yaml), "db", None), "{yaml}");
        }
    }

    #[test]
    fn test_mentions() {
        for (yaml, expected) in [
            ("{ environment: { A: 'postgres://u:p@db:5432/x' } }", true),
            ("{ environment: [HOST=db] }", true),
            ("{ command: [--host, 'db'] }", true),
            ("{ healthcheck: { test: [CMD, ping, db] } }", true),
            ("{ environment: { A: 'mydb db.example.com db_1' } }", false),
            ("{ environment: { db: x }, image: db }", false),
        ] {
            assert_eq!(mentions(&service(yaml), "db"), expected, "{yaml}");
        }
    }
}
