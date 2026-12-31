use indexmap::IndexMap;

use super::models::ComposeService;
use super::models::DEFAULT_NETWORK;
use super::models::Network;
use super::models::Stack;

/// Represents an in-memory editing session for a stack.
/// Tracks changes against the on-disk state.
#[derive(Debug, Clone)]
pub struct PlanState {
    /// The original stack state (loaded from disk)
    pub original: StackSnapshot,
    /// The working copy (reflects current edits)
    pub working: StackSnapshot,
}

/// A snapshot of a stack's compose state at a point in time.
#[derive(Debug, Clone)]
pub struct StackSnapshot {
    pub services: IndexMap<String, ComposeService>,
    pub networks: IndexMap<String, Network>,
}

/// A single edit operation on a service.
#[derive(Debug, Clone)]
#[allow(dead_code)]
pub enum ServiceEdit {
    Add(String, ComposeService),
    Remove(String),
    Modify(String, ComposeService),
    Rename(String, String),    // old_name, new_name
    Duplicate(String, String), // source_name, new_name
}

/// Summary of changes between original and working state.
#[derive(Debug, Clone)]
pub struct ChangeSummary {
    pub added: Vec<String>,
    pub removed: Vec<String>,
    pub modified: Vec<String>,
    pub renamed: Vec<(String, String)>,
    pub networks_changed: bool,
}

impl PlanState {
    /// Create a new PlanState from a stack's current on-disk state.
    pub fn from_stack(stack: &Stack) -> Self {
        let mut services = IndexMap::new();
        for svc in &stack.services {
            services.insert(svc.name.clone(), svc.clone());
        }

        let mut networks = IndexMap::new();
        for net in &stack.networks {
            networks.insert(net.name.clone(), net.clone());
        }

        let snapshot = StackSnapshot { services, networks };

        PlanState {
            original: snapshot.clone(),
            working: snapshot,
        }
    }

    /// Apply an edit operation to the working copy.
    pub fn apply_edit(&mut self, edit: ServiceEdit) {
        match edit {
            ServiceEdit::Add(name, service) => {
                self.working.services.insert(name, service);
            }
            ServiceEdit::Remove(name) => {
                self.working.services.shift_remove(&name);
            }
            ServiceEdit::Modify(name, service) => {
                self.working.services.insert(name, service);
            }
            ServiceEdit::Rename(old_name, new_name) => {
                if let Some(mut svc) = self.working.services.shift_remove(&old_name) {
                    svc.name = new_name.clone();
                    self.working.services.insert(new_name, svc);
                }
            }
            ServiceEdit::Duplicate(source_name, new_name) => {
                if let Some(svc) = self.working.services.get(&source_name) {
                    let mut new_svc = svc.clone();
                    new_svc.name = new_name.clone();
                    new_svc.container_name = None; // Clear container name to avoid conflict
                    // The copy gets its own place on disk.
                    new_svc.compose_file = None;
                    new_svc.folder_path = None;
                    self.working.services.insert(new_name, new_svc);
                }
            }
        }
    }

    /// Add a network to the working copy.
    pub fn add_network(&mut self, name: String, network: Network) {
        self.working.networks.insert(name, network);
    }

    /// Remove a network from the working copy.
    pub fn remove_network(&mut self, name: &str) {
        self.working.networks.shift_remove(name);
    }

    /// The networks that services can join, starting with the default one.
    pub fn network_names(&self) -> Vec<String> {
        let others = self
            .working
            .networks
            .keys()
            .filter(|name| *name != DEFAULT_NETWORK)
            .cloned();
        std::iter::once(DEFAULT_NETWORK.to_owned())
            .chain(others)
            .collect()
    }

    /// The name that a network has in Docker, for use in a compose file.
    pub fn docker_network_name(&self, name: &str) -> String {
        self.working
            .networks
            .get(name)
            .and_then(Network::fixed_name)
            .map(str::to_owned)
            // Docker Compose replaces the variable, so this doesn't depend on the folder's name.
            .unwrap_or_else(|| format!("${{COMPOSE_PROJECT_NAME}}_{name}"))
    }

    /// The services that are in a network.
    pub fn members(&self, network: &str) -> Vec<&str> {
        self.working
            .services
            .iter()
            .filter(|(_, service)| service.joined_networks().iter().any(|n| n == network))
            .map(|(name, _)| name.as_str())
            .collect()
    }

    /// Add a service to a network. It stays in the others.
    pub fn connect(&mut self, service: &str, network: &str) {
        if let Some(service) = self.get_service_mut(service) {
            let mut networks = service.joined_networks();
            if !networks.iter().any(|name| name == network) {
                networks.push(network.to_owned());
            }
            service.set_joined_networks(&networks);
        }
    }

    /// Remove a service from a network. If it was the only one, it falls back to the default one.
    pub fn disconnect(&mut self, service: &str, network: &str) {
        if let Some(service) = self.get_service_mut(service) {
            let mut networks = service.joined_networks();
            networks.retain(|name| name != network);
            if networks.is_empty() {
                networks.push(DEFAULT_NETWORK.to_owned());
            }
            service.set_joined_networks(&networks);
        }
    }

    /// Check if there are any unsaved changes.
    pub fn is_dirty(&self) -> bool {
        let summary = self.change_summary();
        !summary.added.is_empty()
            || !summary.removed.is_empty()
            || !summary.modified.is_empty()
            || !summary.renamed.is_empty()
            || summary.networks_changed
    }

    /// Check if a specific service has been modified.
    pub fn is_service_dirty(&self, name: &str) -> bool {
        match (
            self.original.services.get(name),
            self.working.services.get(name),
        ) {
            (Some(orig), Some(work)) => {
                // Compare serialized forms for deep equality
                let orig_yaml = serde_yaml::to_string(orig).unwrap_or_default();
                let work_yaml = serde_yaml::to_string(work).unwrap_or_default();
                orig_yaml != work_yaml
            }
            (None, Some(_)) => true, // Added
            (Some(_), None) => true, // Removed
            (None, None) => false,
        }
    }

    /// Produce a summary of all changes.
    pub fn change_summary(&self) -> ChangeSummary {
        let mut added = Vec::new();
        let mut removed = Vec::new();
        let mut modified = Vec::new();

        // Find added and modified services
        for (name, work_svc) in &self.working.services {
            match self.original.services.get(name) {
                Some(orig_svc) => {
                    let orig_yaml = serde_yaml::to_string(orig_svc).unwrap_or_default();
                    let work_yaml = serde_yaml::to_string(work_svc).unwrap_or_default();
                    if orig_yaml != work_yaml {
                        modified.push(name.clone());
                    }
                }
                None => {
                    added.push(name.clone());
                }
            }
        }

        // Find removed services
        for name in self.original.services.keys() {
            if !self.working.services.contains_key(name) {
                removed.push(name.clone());
            }
        }

        // Check if networks changed
        let orig_nets_yaml = serde_yaml::to_string(&self.original.networks).unwrap_or_default();
        let work_nets_yaml = serde_yaml::to_string(&self.working.networks).unwrap_or_default();
        let networks_changed = orig_nets_yaml != work_nets_yaml;

        ChangeSummary {
            added,
            removed,
            modified,
            renamed: Vec::new(), // Renames are tracked as remove+add
            networks_changed,
        }
    }

    /// The services that can't run without the given one.
    pub fn dependents(&self, name: &str) -> Vec<&str> {
        let network_mode = format!("service:{name}");
        self.working
            .services
            .iter()
            .filter(|(other, service)| {
                *other != name
                    && (service
                        .depends_on
                        .iter()
                        .any(|dependency| dependency == name)
                        || service
                            .extras
                            .get("network_mode")
                            .is_some_and(|mode| *mode == network_mode.as_str()))
            })
            .map(|(other, _)| other.as_str())
            .collect()
    }

    /// Reset working copy to original state (discard all edits).
    #[allow(dead_code)]
    pub fn reset(&mut self) {
        self.working = self.original.clone();
    }

    /// Commit working state as new original (after successful deploy).
    #[allow(dead_code)]
    pub fn commit(&mut self) {
        self.original = self.working.clone();
    }

    /// The file that a service was read from.
    pub fn source(&self, name: &str) -> Option<&std::path::PathBuf> {
        self.original.services.get(name)?.compose_file.as_ref()
    }

    /// Get a service from the working copy.
    pub fn get_service(&self, name: &str) -> Option<&ComposeService> {
        self.working.services.get(name)
    }

    /// Get a mutable service from the working copy.
    pub fn get_service_mut(&mut self, name: &str) -> Option<&mut ComposeService> {
        self.working.services.get_mut(name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compose::models::ComposeService;
    use crate::compose::models::StackLayout;

    fn make_stack_with_services(names: &[&str]) -> Stack {
        let services = names
            .iter()
            .map(|n| ComposeService::new(n, "nginx:latest"))
            .collect();
        Stack {
            name: "test".to_string(),
            root_path: std::path::PathBuf::from("/tmp/test"),
            layout: StackLayout::Flat,
            services,
            networks: vec![],
            error: None,
        }
    }

    #[test]
    fn test_plan_state_from_stack() {
        let stack = make_stack_with_services(&["web", "db"]);
        let plan = PlanState::from_stack(&stack);
        assert!(plan.original.services.contains_key("web"));
        assert!(plan.original.services.contains_key("db"));
        assert!(!plan.is_dirty());
    }

    #[test]
    fn test_add_service() {
        let stack = make_stack_with_services(&["web"]);
        let mut plan = PlanState::from_stack(&stack);
        plan.apply_edit(ServiceEdit::Add(
            "cache".to_string(),
            ComposeService::new("cache", "redis:7"),
        ));
        assert!(plan.is_dirty());
        let summary = plan.change_summary();
        assert!(summary.added.contains(&"cache".to_string()));
        assert!(summary.removed.is_empty());
        assert!(summary.modified.is_empty());
    }

    #[test]
    fn test_remove_service() {
        let stack = make_stack_with_services(&["web", "db"]);
        let mut plan = PlanState::from_stack(&stack);
        plan.apply_edit(ServiceEdit::Remove("db".to_string()));
        assert!(plan.is_dirty());
        let summary = plan.change_summary();
        assert!(summary.removed.contains(&"db".to_string()));
        assert!(summary.added.is_empty());
    }

    #[test]
    fn test_modify_service() {
        let stack = make_stack_with_services(&["web"]);
        let mut plan = PlanState::from_stack(&stack);
        let mut modified = ComposeService::new("web", "nginx:1.25");
        modified.name = "web".to_string();
        plan.apply_edit(ServiceEdit::Modify("web".to_string(), modified));
        assert!(plan.is_dirty());
        let summary = plan.change_summary();
        assert!(summary.modified.contains(&"web".to_string()));
    }

    #[test]
    fn test_rename_service() {
        let stack = make_stack_with_services(&["web"]);
        let mut plan = PlanState::from_stack(&stack);
        plan.apply_edit(ServiceEdit::Rename(
            "web".to_string(),
            "frontend".to_string(),
        ));
        assert!(!plan.working.services.contains_key("web"));
        assert!(plan.working.services.contains_key("frontend"));
        assert!(plan.is_dirty());
    }

    #[test]
    fn test_duplicate_service() {
        let stack = make_stack_with_services(&["web"]);
        let mut plan = PlanState::from_stack(&stack);
        plan.apply_edit(ServiceEdit::Duplicate(
            "web".to_string(),
            "web2".to_string(),
        ));
        assert!(plan.working.services.contains_key("web"));
        assert!(plan.working.services.contains_key("web2"));
        // Duplicated service should have no container_name
        assert!(plan.working.services["web2"].container_name.is_none());
    }

    #[test]
    fn test_reset() {
        let stack = make_stack_with_services(&["web"]);
        let mut plan = PlanState::from_stack(&stack);
        plan.apply_edit(ServiceEdit::Add(
            "cache".to_string(),
            ComposeService::new("cache", "redis:7"),
        ));
        assert!(plan.is_dirty());
        plan.reset();
        assert!(!plan.is_dirty());
        assert!(!plan.working.services.contains_key("cache"));
    }

    #[test]
    fn test_commit() {
        let stack = make_stack_with_services(&["web"]);
        let mut plan = PlanState::from_stack(&stack);
        plan.apply_edit(ServiceEdit::Add(
            "cache".to_string(),
            ComposeService::new("cache", "redis:7"),
        ));
        plan.commit();
        // After commit, original reflects the new state
        assert!(plan.original.services.contains_key("cache"));
        assert!(!plan.is_dirty());
    }

    #[test]
    fn test_dependents() {
        let mut plan = PlanState::from_stack(&make_stack_with_services(&["web", "vpn", "db"]));
        let web = plan.get_service_mut("web").unwrap();
        web.depends_on = crate::compose::syntax::Names::List(vec!["db".to_owned()]);
        web.extras
            .insert("network_mode".to_owned(), "service:vpn".into());

        assert_eq!(plan.dependents("db"), ["web"]);
        assert_eq!(plan.dependents("vpn"), ["web"]);
        assert!(plan.dependents("web").is_empty());
    }

    #[test]
    fn test_connect_and_disconnect() {
        use crate::compose::syntax::Names;

        let mut plan = PlanState::from_stack(&make_stack_with_services(&["web", "db", "vpn"]));
        let vpn = plan.get_service_mut("vpn").unwrap();
        vpn.extras.insert("network_mode".to_owned(), "host".into());
        let networks =
            |plan: &PlanState, name: &str| plan.get_service(name).unwrap().networks.clone();
        let list = |names: &[&str]| Names::List(names.iter().map(|n| (*n).to_owned()).collect());

        // The service still reaches those in the default network.
        plan.connect("web", "proxy");
        assert_eq!(networks(&plan, "web"), list(&["default", "proxy"]));
        plan.connect("web", "proxy");
        assert_eq!(networks(&plan, "web"), list(&["default", "proxy"]));
        plan.connect("vpn", "proxy");
        assert_eq!(networks(&plan, "vpn"), list(&[]));
        assert_eq!(plan.members("proxy"), ["web"]);
        assert_eq!(plan.members("default"), ["web", "db"]);

        plan.disconnect("web", "default");
        assert_eq!(networks(&plan, "web"), list(&["proxy"]));
        plan.disconnect("web", "proxy");
        assert_eq!(networks(&plan, "web"), list(&[]));

        // Options are kept.
        let options = serde_json::json!({ "ipv4_address": "10.0.0.2" });
        plan.get_service_mut("db").unwrap().networks =
            Names::Map([("a".to_owned(), options.clone())].into());
        plan.connect("db", "b");
        assert_eq!(
            networks(&plan, "db"),
            Names::Map(
                [
                    ("a".to_owned(), options),
                    ("b".to_owned(), serde_json::Value::Null)
                ]
                .into()
            )
        );
    }

    #[test]
    fn test_docker_network_name() {
        let yaml = "
networks:
  own: {}
  named: { name: x }
  outside: { external: true }
  legacy: { external: { name: y } }
";
        let mut stack = make_stack_with_services(&[]);
        stack.networks = crate::compose::yaml_io::parse_compose_string(yaml)
            .unwrap()
            .networks
            .into_iter()
            .map(|(name, network)| Network { name, ..network })
            .collect();
        let plan = PlanState::from_stack(&stack);
        for (name, expected) in [
            ("default", "${COMPOSE_PROJECT_NAME}_default"),
            ("own", "${COMPOSE_PROJECT_NAME}_own"),
            ("named", "x"),
            ("outside", "outside"),
            ("legacy", "y"),
        ] {
            assert_eq!(plan.docker_network_name(name), expected);
        }
        assert_eq!(plan.network_names()[..2], ["default", "own"]);
    }

    #[test]
    fn test_add_remove_network() {
        let stack = make_stack_with_services(&["web"]);
        let mut plan = PlanState::from_stack(&stack);
        plan.add_network(
            "frontend".to_string(),
            crate::compose::models::Network::new("frontend"),
        );
        assert!(plan.change_summary().networks_changed);
        plan.remove_network("frontend");
        assert!(!plan.change_summary().networks_changed);
    }
}
