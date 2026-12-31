use anyhow::Result;
use anyhow::ensure;
use indexmap::IndexMap;

use super::deploy;
use super::models::ComposeService;
use super::models::DEFAULT_NETWORK;
use super::models::Network;
use super::models::Stack;
use super::references;

/// Represents an in-memory editing session for a stack.
/// Tracks changes against the on-disk state.
#[derive(Debug, Clone)]
pub struct PlanState {
    /// The original stack state (loaded from disk)
    pub original: StackSnapshot,
    /// The working copy (reflects current edits)
    pub working: StackSnapshot,
    /// The original names of renamed services, by their current ones.
    renames: IndexMap<String, String>,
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
            renames: IndexMap::new(),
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
                self.renames.shift_remove(&name);
            }
            ServiceEdit::Modify(name, service) => {
                self.working.services.insert(name, service);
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

    /// Makes sure that a new service can have the name.
    pub fn check_new_name(&self, name: &str) -> Result<()> {
        ensure!(!name.is_empty(), "The service needs a name");
        ensure!(
            deploy::is_valid_name(name),
            "The name may only have letters, digits, “.”, “_” and “-”"
        );
        ensure!(
            !self.working.services.contains_key(name),
            "The stack already has a service “{name}”"
        );
        if let Some(current) = self.current_name(name) {
            anyhow::bail!(
                "“{name}” is the saved name of “{current}”. Save the stack before you use it again"
            );
        }
        Ok(())
    }

    /// Give a service another name, also in the services that refer to it.
    ///
    /// It keeps its place and its file. Nothing is changed if the name can't be used.
    pub fn rename(&mut self, old: &str, new: &str) -> Result<()> {
        if old == new {
            return Ok(());
        }
        let origin = self.origin(old).map(str::to_owned);
        if origin.as_deref() != Some(new) {
            self.check_new_name(new)?;
            ensure!(
                !self.original.services.contains_key(new),
                "The service “{new}” was removed. Save the stack before you use its name again"
            );
        }

        let file = self
            .get_service(old)
            .and_then(|service| service.compose_file.clone());
        self.working.services = std::mem::take(&mut self.working.services)
            .into_iter()
            .map(|(name, mut service)| {
                references::rename(&mut service, old, new, file.as_deref());
                if name == old {
                    service.name = new.to_owned();
                    (new.to_owned(), service)
                } else {
                    (name, service)
                }
            })
            .collect();

        self.renames.shift_remove(old);
        if let Some(origin) = origin.filter(|origin| origin != new) {
            self.renames.insert(new.to_owned(), origin);
        }
        Ok(())
    }

    /// The name that a service of the working copy has on disk. Not set for a new one.
    pub fn origin(&self, name: &str) -> Option<&str> {
        self.renames
            .get(name)
            .or_else(|| self.original.services.get_key_value(name).map(|(k, _)| k))
            .map(String::as_str)
    }

    /// The name that a service on disk has in the working copy. Not set for a removed one.
    pub fn current_name<'a>(&'a self, origin: &'a str) -> Option<&'a str> {
        self.renames
            .iter()
            .find(|(_, original)| *original == origin)
            .map(|(name, _)| name.as_str())
            .or_else(|| {
                (self.original.services.contains_key(origin)
                    && self.working.services.contains_key(origin))
                .then_some(origin)
            })
    }

    /// Whether Docker Compose starts `other` before `name`, directly or because of others.
    pub fn waits_for(&self, name: &str, other: &str) -> bool {
        let mut seen = vec![name];
        let mut next = 0;
        while let Some(name) = seen.get(next) {
            let service = self.working.services.get(*name);
            for dependency in service
                .map(references::start_dependencies)
                .unwrap_or_default()
            {
                if dependency == other {
                    return true;
                }
                if !seen.contains(&dependency) {
                    seen.push(dependency);
                }
            }
            next += 1;
        }
        false
    }

    /// The other services that have the name of a service in their settings.
    pub fn mentions(&self, name: &str, except: &str) -> Vec<&str> {
        self.working
            .services
            .iter()
            .filter(|(other, service)| *other != except && references::mentions(service, name))
            .map(|(other, _)| other.as_str())
            .collect()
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
            _ if self.renames.contains_key(name) => true,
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
            let origin = self.origin(name);
            match origin.and_then(|origin| self.original.services.get(origin)) {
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
            if self.current_name(name).is_none() {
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
            renamed: self
                .renames
                .iter()
                .map(|(new, old)| (old.clone(), new.clone()))
                .collect(),
            networks_changed,
        }
    }

    /// The services that can't run without the given one.
    pub fn dependents(&self, name: &str) -> Vec<&str> {
        let file = self
            .get_service(name)
            .and_then(|service| service.compose_file.as_deref());
        self.working
            .services
            .iter()
            .filter(|(other, service)| *other != name && references::refers_to(service, name, file))
            .map(|(other, _)| other.as_str())
            .collect()
    }

    /// Reset working copy to original state (discard all edits).
    #[allow(dead_code)]
    pub fn reset(&mut self) {
        self.working = self.original.clone();
        self.renames.clear();
    }

    /// Commit working state as new original (after successful deploy).
    #[allow(dead_code)]
    pub fn commit(&mut self) {
        self.original = self.working.clone();
        self.renames.clear();
    }

    /// The file that a service was read from, by its name there.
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
        plan.rename("web", "frontend").unwrap();
        assert!(!plan.working.services.contains_key("web"));
        assert_eq!(plan.get_service("frontend").unwrap().name, "frontend");
        assert!(plan.is_dirty() && plan.is_service_dirty("frontend"));

        let summary = plan.change_summary();
        assert_eq!(summary.renamed, [("web".to_owned(), "frontend".to_owned())]);
        assert!(summary.added.is_empty() && summary.removed.is_empty());
        assert!(summary.modified.is_empty());

        // Back to where it started.
        plan.rename("frontend", "www").unwrap();
        plan.rename("www", "web").unwrap();
        assert!(!plan.is_dirty());

        plan.rename("web", "www").unwrap();
        plan.apply_edit(ServiceEdit::Remove("www".to_owned()));
        let summary = plan.change_summary();
        assert_eq!(summary.removed, ["web"]);
        assert!(summary.renamed.is_empty());
    }

    #[test]
    fn test_rename_keeps_place_and_references() {
        let mut plan = PlanState::from_stack(&make_stack_with_services(&["db", "web"]));
        let web = plan.get_service_mut("web").unwrap();
        web.depends_on = crate::compose::syntax::Names::List(vec!["db".to_owned()]);
        web.add_env("DB", "sql://db:1");
        plan.rename("db", "pg").unwrap();

        let names: Vec<_> = plan.working.services.keys().collect();
        assert_eq!(names, ["pg", "web"]);
        assert_eq!(plan.dependents("pg"), ["web"]);
        assert_eq!(plan.mentions("db", "pg"), ["web"]);
        assert_eq!(plan.change_summary().modified, ["web"]);
    }

    #[test]
    fn test_names_that_are_taken() {
        let mut plan = PlanState::from_stack(&make_stack_with_services(&["a", "b", "c"]));
        plan.apply_edit(ServiceEdit::Remove("c".to_owned()));
        plan.rename("a", "x").unwrap();

        for name in ["", "x", "a b", ".a", "a", "c"] {
            assert!(plan.rename("b", name).is_err(), "{name}");
        }
        assert!(plan.get_service("b").is_some());
        // The removed one can be added again, but the file still has the renamed one.
        assert!(plan.check_new_name("c").is_ok());
        assert!(plan.check_new_name("a").is_err());
    }

    #[test]
    fn test_waits_for() {
        let mut plan = PlanState::from_stack(&make_stack_with_services(&["a", "b", "c", "d"]));
        let list = |name: &str| crate::compose::syntax::Names::List(vec![name.to_owned()]);
        plan.get_service_mut("a").unwrap().depends_on = list("b");
        let b = plan.get_service_mut("b").unwrap();
        b.extras
            .insert("network_mode".to_owned(), "service:c".into());
        // A loop must not hang.
        plan.get_service_mut("c").unwrap().depends_on = list("a");

        assert!(plan.waits_for("a", "c"));
        assert!(plan.waits_for("c", "b"));
        assert!(!plan.waits_for("a", "d"));
        assert!(!plan.waits_for("d", "a"));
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
