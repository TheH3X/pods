//! The alternative notations that the compose specification allows for the same key.

use std::fmt;

use indexmap::IndexMap;
use serde::Deserialize;
use serde::Deserializer;
use serde::Serialize;
use serde::de;
use serde_json::Value;

/// A port or volume in short (`"8080:80"`) or long (`target: 80`) notation.
///
/// It is written back in the notation that it was read in.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(untagged)]
pub enum Entry {
    Short(String),
    Long(IndexMap<String, Value>),
}

impl From<String> for Entry {
    fn from(value: String) -> Self {
        Self::Short(value)
    }
}

impl PartialEq<&str> for Entry {
    fn eq(&self, other: &&str) -> bool {
        matches!(self, Self::Short(value) if value == other)
    }
}

impl fmt::Display for Entry {
    /// Formats the long notation the way the short notation would look.
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let map = match self {
            Self::Short(value) => return f.write_str(value),
            Self::Long(map) => map,
        };

        let mut parts = ["host_ip", "published", "source", "target"]
            .into_iter()
            .filter_map(|key| map.get(key))
            .map(scalar_to_string);

        if let Some(first) = parts.next() {
            f.write_str(&first)?;
        }
        parts.try_for_each(|part| write!(f, ":{part}"))?;

        match map.get("protocol").and_then(Value::as_str) {
            Some(protocol) if protocol != "tcp" => write!(f, "/{protocol}"),
            _ => Ok(()),
        }
    }
}

impl<'de> Deserialize<'de> for Entry {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        match Value::deserialize(deserializer)? {
            Value::Object(map) => Ok(Self::Long(map.into_iter().collect())),
            value @ (Value::String(_) | Value::Number(_)) => {
                Ok(Self::Short(scalar_to_string(&value)))
            }
            _ => Err(de::Error::custom("expected a string, a number or a map")),
        }
    }
}

/// Names (`depends_on`, `networks`) as a list, or as a map from name to options.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Names {
    List(Vec<String>),
    Map(IndexMap<String, Value>),
}

impl Default for Names {
    fn default() -> Self {
        Self::List(Vec::new())
    }
}

impl Names {
    pub fn is_empty(&self) -> bool {
        self.iter().next().is_none()
    }

    pub fn iter(&self) -> Box<dyn Iterator<Item = &String> + '_> {
        match self {
            Self::List(names) => Box::new(names.iter()),
            Self::Map(names) => Box::new(names.keys()),
        }
    }

    /// The same notation with other names. Those that stay keep their place and options.
    pub fn with_names(&self, names: &[String]) -> Self {
        let mut all: Vec<_> = self.iter().filter(|n| names.contains(n)).cloned().collect();
        for name in names {
            if !all.contains(name) {
                all.push(name.clone());
            }
        }
        match self {
            Self::List(_) => Self::List(all),
            Self::Map(options) => Self::Map(
                all.into_iter()
                    .map(|name| {
                        let options = options.get(&name).cloned().unwrap_or_default();
                        (name, options)
                    })
                    .collect(),
            ),
        }
    }
}

/// Reads `environment` as a map, or as a list of `KEY=value` or `KEY`.
///
/// A `KEY` without a value is taken from the shell and is the same as a null in the map.
pub(super) fn environment<'de, D>(deserializer: D) -> Result<IndexMap<String, Value>, D::Error>
where
    D: Deserializer<'de>,
{
    Ok(match MapOrList::<Value>::deserialize(deserializer)? {
        MapOrList::Map(map) => map,
        MapOrList::List(list) => list
            .into_iter()
            .map(|item| match item.split_once('=') {
                Some((key, value)) => (key.to_owned(), Value::String(value.to_owned())),
                None => (item, Value::Null),
            })
            .collect(),
        MapOrList::Empty => IndexMap::new(),
    })
}

/// Reads `labels` as a map, or as a list of `key=value` or `key`.
pub(super) fn labels<'de, D>(deserializer: D) -> Result<IndexMap<String, String>, D::Error>
where
    D: Deserializer<'de>,
{
    Ok(
        match MapOrList::<Option<Label>>::deserialize(deserializer)? {
            MapOrList::Map(map) => map
                .into_iter()
                .map(|(key, value)| (key, value.map(|label| label.0).unwrap_or_default()))
                .collect(),
            MapOrList::List(list) => list
                .into_iter()
                .map(|item| match item.split_once('=') {
                    Some((key, value)) => (key.to_owned(), value.to_owned()),
                    None => (item, String::new()),
                })
                .collect(),
            MapOrList::Empty => IndexMap::new(),
        },
    )
}

/// A label value. Plain YAML booleans and numbers are read as text.
struct Label(String);

impl<'de> Deserialize<'de> for Label {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        String::deserialize(deserializer).map(Self)
    }
}

enum MapOrList<V> {
    Map(IndexMap<String, V>),
    List(Vec<String>),
    Empty,
}

// Not derived with `untagged`, because that buffers the values and so loses the text of plain
// numbers such as `1.10`.
impl<'de, V: Deserialize<'de>> Deserialize<'de> for MapOrList<V> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Visitor<V>(std::marker::PhantomData<V>);

        impl<'de, V: Deserialize<'de>> de::Visitor<'de> for Visitor<V> {
            type Value = MapOrList<V>;

            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("a map or a list of strings")
            }

            fn visit_map<A: de::MapAccess<'de>>(self, map: A) -> Result<Self::Value, A::Error> {
                IndexMap::deserialize(de::value::MapAccessDeserializer::new(map))
                    .map(MapOrList::Map)
            }

            fn visit_seq<A: de::SeqAccess<'de>>(self, seq: A) -> Result<Self::Value, A::Error> {
                Vec::deserialize(de::value::SeqAccessDeserializer::new(seq)).map(MapOrList::List)
            }

            fn visit_unit<E: de::Error>(self) -> Result<Self::Value, E> {
                Ok(MapOrList::Empty)
            }
        }

        deserializer.deserialize_any(Visitor(std::marker::PhantomData))
    }
}

fn scalar_to_string(value: &Value) -> String {
    match value {
        Value::String(value) => value.clone(),
        value => value.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use crate::compose::yaml_io::parse_compose_string;
    use crate::compose::yaml_io::serialize_compose;

    const YAML: &str = r#"
services:
  web:
    image: nginx
    depends_on:
      db:
        condition: service_healthy
    ports:
      - 9000
      - "8080:80"
      - target: 53
        published: "5353"
        protocol: udp
    volumes:
      - type: bind
        source: ./data
        target: /data
    environment:
      - TZ=Europe/Berlin
      - OPTS=a=b
      - FROM_SHELL
    labels:
      - traefik.enable=true
    networks:
      proxy:
        ipv4_address: 10.0.0.2
  db:
    image: postgres
    labels:
      enabled: true
      version: 1.10
      empty:
networks:
  proxy:
    external:
      name: traefik
"#;

    #[test]
    fn test_alternative_notations() {
        let compose = parse_compose_string(YAML).unwrap();

        let web = &compose.services["web"];
        assert_eq!(web.depends_on.iter().collect::<Vec<_>>(), ["db"]);
        assert_eq!(web.networks.iter().collect::<Vec<_>>(), ["proxy"]);
        let ports: Vec<_> = web.ports.iter().map(ToString::to_string).collect();
        assert_eq!(ports, ["9000", "8080:80", "5353:53/udp"]);
        assert_eq!(web.volumes[0].to_string(), "./data:/data");
        assert_eq!(web.environment["TZ"], "Europe/Berlin");
        assert_eq!(web.environment["OPTS"], "a=b");
        assert!(web.environment["FROM_SHELL"].is_null());
        assert_eq!(web.labels["traefik.enable"], "true");

        let db = &compose.services["db"];
        assert_eq!(db.labels["enabled"], "true");
        assert_eq!(db.labels["version"], "1.10");
        assert_eq!(db.labels["empty"], "");

        assert!(compose.networks["proxy"].is_external());
    }

    #[test]
    fn test_long_notations_survive_a_round_trip() {
        let yaml = serialize_compose(&parse_compose_string(YAML).unwrap()).unwrap();
        for part in [
            "condition: service_healthy",
            "protocol: udp",
            "type: bind",
            "ipv4_address: 10.0.0.2",
            "name: traefik",
        ] {
            assert!(yaml.contains(part), "{part} is missing in:\n{yaml}");
        }
    }
}
