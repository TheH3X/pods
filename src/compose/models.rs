use indexmap::IndexMap;
use serde::Deserialize;
use serde::Serialize;
use serde_json::Value;

use super::syntax::Entry;
use super::syntax::Names;
use super::syntax::{self};

/// The network of a project that services are in unless they name others.
pub const DEFAULT_NETWORK: &str = "default";

/// Layout type for a stack on disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StackLayout {
    /// A single docker-compose.yml with all services
    Flat,
    /// A parent compose file that includes those of the service subdirectories
    Modular,
    /// A folder with per-service subdirectories containing compose.yml
    Nested,
}

/// A discovered stack: a collection of services with a shared root path.
#[derive(Debug, Clone)]
pub struct Stack {
    pub name: String,
    pub root_path: std::path::PathBuf,
    pub layout: StackLayout,
    pub services: Vec<ComposeService>,
    pub networks: Vec<Network>,
    /// Why (part of) the stack could not be read. Services from files that failed to parse are
    /// missing from `services`, so such a stack must not be written back to disk.
    pub error: Option<String>,
}

/// A single compose service definition.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ComposeService {
    /// Service name from the compose map key (not serialized into YAML)
    #[serde(skip)]
    pub name: String,
    /// For nested layout, the path to the service's directory
    #[serde(skip)]
    pub folder_path: Option<std::path::PathBuf>,
    /// The file that defines the service. Not set for services that aren't on disk yet.
    #[serde(skip)]
    pub compose_file: Option<std::path::PathBuf>,

    /// Container image
    pub image: Option<String>,
    /// Explicit container name
    #[serde(skip_serializing_if = "Option::is_none")]
    pub container_name: Option<String>,
    /// Restart policy
    #[serde(skip_serializing_if = "Option::is_none")]
    pub restart: Option<String>,
    /// Build context
    #[serde(skip_serializing_if = "Option::is_none")]
    pub build: Option<Value>,
    /// Command override
    #[serde(skip_serializing_if = "Option::is_none")]
    pub command: Option<Value>,
    /// Entrypoint override
    #[serde(skip_serializing_if = "Option::is_none")]
    pub entrypoint: Option<Value>,
    /// Depends-on
    #[serde(default, skip_serializing_if = "Names::is_empty")]
    pub depends_on: Names,

    /// Port mappings (e.g., "8080:80")
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ports: Vec<Entry>,
    /// Volume/bind mounts (e.g., "./data:/app/data")
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub volumes: Vec<Entry>,
    /// Environment variables
    #[serde(
        default,
        deserialize_with = "syntax::environment",
        skip_serializing_if = "IndexMap::is_empty"
    )]
    pub environment: IndexMap<String, Value>,
    /// Labels
    #[serde(
        default,
        deserialize_with = "syntax::labels",
        skip_serializing_if = "IndexMap::is_empty"
    )]
    pub labels: IndexMap<String, String>,

    /// Networks this service belongs to
    #[serde(default, skip_serializing_if = "Names::is_empty")]
    pub networks: Names,

    /// All unmodeled keys go here to be preserved when writing back (raw-merge)
    #[serde(flatten)]
    pub extras: IndexMap<String, Value>,
}

impl Default for ComposeService {
    fn default() -> Self {
        Self {
            name: String::new(),
            folder_path: None,
            compose_file: None,
            image: None,
            container_name: None,
            restart: Some("unless-stopped".to_string()),
            build: None,
            command: None,
            entrypoint: None,
            depends_on: Names::default(),
            ports: Vec::new(),
            volumes: Vec::new(),
            environment: IndexMap::new(),
            labels: IndexMap::new(),
            networks: Names::default(),
            extras: IndexMap::new(),
        }
    }
}

impl ComposeService {
    /// Create a new service with just a name and image.
    pub fn new(name: &str, image: &str) -> Self {
        Self {
            name: name.to_string(),
            image: Some(image.to_string()),
            ..Default::default()
        }
    }

    /// Get the first port mapping's external port, if any.
    #[allow(dead_code)]
    pub fn first_external_port(&self) -> Option<String> {
        self.ports.first().and_then(|p| {
            let port = p.to_string();
            port.split(':').next().map(str::to_string)
        })
    }

    /// Add a port mapping in "host:container" format.
    #[allow(dead_code)]
    pub fn add_port(&mut self, host: &str, container: &str) {
        self.ports.push(format!("{}:{}", host, container).into());
    }

    /// Whether the service can join networks. Otherwise it uses the one of the host or of another
    /// container.
    pub fn can_join_networks(&self) -> bool {
        !self.extras.contains_key("network_mode")
    }

    /// The networks that the service is in, whether it names them or not.
    pub fn joined_networks(&self) -> Vec<String> {
        if !self.can_join_networks() {
            Vec::new()
        } else if self.networks.is_empty() {
            vec![DEFAULT_NETWORK.to_owned()]
        } else {
            self.networks.iter().cloned().collect()
        }
    }

    /// Changes the networks that the service is in. It is always in at least the default one.
    pub fn set_joined_networks(&mut self, names: &[String]) {
        let joined = self.joined_networks();
        let is_same = joined.len() == names.len() && joined.iter().all(|name| names.contains(name));
        if is_same || !self.can_join_networks() {
            return;
        }
        self.networks = match names {
            [name] if name == DEFAULT_NETWORK => Names::default(),
            names => self.networks.with_names(names),
        };
    }

    /// Add a volume/bind mount in "host:container" format.
    #[allow(dead_code)]
    pub fn add_volume(&mut self, host: &str, container: &str) {
        self.volumes.push(format!("{}:{}", host, container).into());
    }

    /// Add an environment variable.
    #[allow(dead_code)]
    pub fn add_env(&mut self, key: &str, value: &str) {
        self.environment
            .insert(key.to_string(), Value::String(value.to_string()));
    }

    /// Add a label.
    #[allow(dead_code)]
    pub fn add_label(&mut self, key: &str, value: &str) {
        self.labels.insert(key.to_string(), value.to_string());
    }
}

/// A Docker network definition.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Network {
    /// Network name from the compose map key (not serialized into YAML)
    #[serde(skip)]
    pub name: String,

    /// Network driver (e.g., "bridge", "overlay")
    #[serde(skip_serializing_if = "Option::is_none")]
    pub driver: Option<String>,
    /// Whether this is an external network: a bool, or the legacy `{ name: ... }` map
    #[serde(skip_serializing_if = "Option::is_none")]
    pub external: Option<Value>,
    /// IPAM configuration
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ipam: Option<Value>,
    /// Enable IPv6
    #[serde(skip_serializing_if = "Option::is_none")]
    pub enable_ipv6: Option<bool>,

    /// All unmodeled keys
    #[serde(flatten)]
    pub extras: IndexMap<String, Value>,
}

impl Default for Network {
    fn default() -> Self {
        Self {
            name: String::new(),
            driver: Some("bridge".to_string()),
            external: None,
            ipam: None,
            enable_ipv6: None,
            extras: IndexMap::new(),
        }
    }
}

impl Network {
    pub fn new(name: &str) -> Self {
        Self {
            name: name.to_string(),
            ..Default::default()
        }
    }

    /// Create an external network reference.
    pub fn external(name: &str) -> Self {
        Self {
            name: name.to_string(),
            external: Some(Value::Bool(true)),
            driver: None,
            ..Default::default()
        }
    }

    pub fn is_external(&self) -> bool {
        match &self.external {
            Some(Value::Bool(external)) => *external,
            Some(Value::Object(_)) => true,
            _ => false,
        }
    }

    /// The name in Docker, if it doesn't depend on the project.
    pub fn fixed_name(&self) -> Option<&str> {
        self.external
            .as_ref()
            .and_then(|external| external.get("name"))
            .or_else(|| self.extras.get("name"))
            .and_then(Value::as_str)
            .or_else(|| self.is_external().then_some(self.name.as_str()))
    }

    /// Extract subnet from IPAM config, if present.
    pub fn subnet(&self) -> Option<String> {
        self.ipam.as_ref().and_then(|ipam| {
            ipam.get("config")
                .and_then(|c| c.as_array())
                .and_then(|arr| arr.first())
                .and_then(|entry| entry.get("subnet"))
                .and_then(|s| s.as_str())
                .map(String::from)
        })
    }
}
