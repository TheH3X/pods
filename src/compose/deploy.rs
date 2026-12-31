use std::collections::BTreeSet;
use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::path::PathBuf;

use anyhow::Context;
use anyhow::Result;
use anyhow::bail;
use anyhow::ensure;
use indexmap::IndexMap;
use serde_yaml::Mapping;
use serde_yaml::Value;
use similar::TextDiff;

use super::backup;
use super::discovery;
use super::include;
use super::models::ComposeService;
use super::models::Network;
use super::models::StackLayout;
use super::plan::PlanState;
use super::yaml_edit;
use super::yaml_io;

/// Deployment options controlling how the plan state is written to disk.
#[derive(Debug, Clone)]
#[allow(dead_code)]
pub struct DeployOptions {
    /// Whether to create a backup before writing.
    pub create_backup: bool,
    /// Whether to run `docker compose up -d` after writing.
    pub compose_up: bool,
    /// Whether to pull images before composing up.
    pub pull_first: bool,
}

impl Default for DeployOptions {
    fn default() -> Self {
        Self {
            create_backup: true,
            compose_up: true,
            pull_first: false,
        }
    }
}

/// Write the plan state to disk, and return the files that were changed.
///
/// Every service is written to the file that it was read from. Only what was edited is changed
/// there, so comments and formatting are kept. In a stack with one folder per service, a new
/// service gets a folder of its own, and the folder of a removed one stays.
///
/// Nothing is written if any of the changes can't be made. The plan should be loaded again
/// afterwards, because it doesn't know the files of new services.
pub fn write_to_disk(
    stack_path: &Path,
    layout: &StackLayout,
    plan: &PlanState,
    options: &DeployOptions,
) -> Result<Vec<PathBuf>> {
    let changes = Changes::new(stack_path, layout, plan)?.collect()?;
    if changes.is_empty() {
        return Ok(Vec::new());
    }

    if options.create_backup {
        backup::create_snapshot(stack_path).context("Failed to create a backup")?;
    }

    write_files(stack_path, &changes)?;

    if *layout != StackLayout::Flat {
        // Give new services a place for their data.
        for (path, _) in changes.iter().filter(|(_, change)| change.is_new) {
            if let Some(dir) = path.parent().filter(|dir| *dir != stack_path) {
                fs::create_dir_all(dir.join("appdata"))?;
            }
        }
    }

    Ok(changes.into_keys().collect())
}

/// The changes that `write_to_disk` would make, as a unified diff.
pub fn preview(stack_path: &Path, layout: &StackLayout, plan: &PlanState) -> Result<String> {
    let changes = Changes::new(stack_path, layout, plan)?.collect()?;
    ensure_inside(stack_path, &changes)?;

    let mut diff = String::new();
    for (path, change) in &changes {
        let name = path.strip_prefix(stack_path)?.display().to_string();
        let old = if change.is_new {
            String::new()
        } else {
            read(path)?.0
        };
        let new = change.content.as_deref().unwrap_or_default();
        let (before, after) = (format!("a/{name}"), format!("b/{name}"));
        diff.push_str(
            &TextDiff::from_lines(old.as_str(), new)
                .unified_diff()
                .header(
                    if change.is_new { "/dev/null" } else { &before },
                    match change.content {
                        Some(_) => &after,
                        None => "/dev/null",
                    },
                )
                .to_string(),
        );
    }
    Ok(diff)
}

/// What happens to a file.
#[derive(Debug)]
pub(super) struct Change {
    /// The new content, or `None` to delete the file.
    pub(super) content: Option<String>,
    pub(super) is_new: bool,
}

fn ensure_inside(stack_path: &Path, changes: &IndexMap<PathBuf, Change>) -> Result<()> {
    for path in changes.keys() {
        ensure!(
            path.starts_with(stack_path),
            "{} is outside of the stack and may be used by others, so it isn't changed",
            path.display()
        );
    }
    Ok(())
}

pub(super) fn write_files(stack_path: &Path, changes: &IndexMap<PathBuf, Change>) -> Result<()> {
    ensure_inside(stack_path, changes)?;
    for (path, change) in changes {
        match &change.content {
            Some(content) => {
                if let Some(dir) = path.parent() {
                    fs::create_dir_all(dir)
                        .with_context(|| format!("Failed to create {}", dir.display()))?;
                }
                fs::write(path, content)
            }
            None => fs::remove_file(path),
        }
        .with_context(|| format!("Failed to write {}", path.display()))?;
    }
    Ok(())
}

struct Changes<'a> {
    layout: &'a StackLayout,
    plan: &'a PlanState,
    root_file: PathBuf,
    /// The file of every service in the working copy.
    targets: HashMap<&'a str, PathBuf>,
    /// The include element of the root file, before and after.
    includes: Option<(Value, Value)>,
    /// Files of removed services that are no longer part of the stack.
    dropped: BTreeSet<PathBuf>,
}

impl<'a> Changes<'a> {
    fn new(stack_path: &Path, layout: &'a StackLayout, plan: &'a PlanState) -> Result<Self> {
        let root_file = discovery::find_compose_file(stack_path)
            .unwrap_or_else(|| stack_path.join("compose.yml"));

        let mut targets = HashMap::new();
        for (name, service) in &plan.working.services {
            let known = plan.source(name).or(service.compose_file.as_ref());
            let target = match (known, layout) {
                (Some(file), _) => file.clone(),
                (None, StackLayout::Flat) => root_file.clone(),
                (None, StackLayout::Nested | StackLayout::Modular) => {
                    ensure!(
                        is_valid_name(name),
                        "“{name}” can't be used as a service name"
                    );
                    let dir = stack_path.join(name);
                    discovery::find_compose_file(&dir).unwrap_or_else(|| dir.join("compose.yml"))
                }
            };
            targets.insert(name.as_str(), target);
        }

        let mut changes = Self {
            layout,
            plan,
            root_file,
            targets,
            includes: None,
            dropped: BTreeSet::new(),
        };
        changes.dropped = changes.dropped_files()?;
        if *layout == StackLayout::Modular {
            changes.update_includes(stack_path)?;
        }
        Ok(changes)
    }

    /// Files other than the root file that lost all of their services.
    fn dropped_files(&self) -> Result<BTreeSet<PathBuf>> {
        let mut files = BTreeSet::new();
        for name in self.plan.original.services.keys() {
            let Some(file) = self.plan.source(name) else {
                continue;
            };
            if *file == self.root_file
                || files.contains(file)
                || self.targets.values().any(|target| target == file)
            {
                continue;
            }
            // The plan may not know everything that is in the file.
            let compose = read(file)?.1;
            if compose.extras.get("include").is_none()
                && compose
                    .services
                    .keys()
                    .all(|name| self.plan.source(name) == Some(file))
            {
                files.insert(file.clone());
            }
        }
        Ok(files)
    }

    fn update_includes(&mut self, stack_path: &Path) -> Result<()> {
        let (_, compose) = read(&self.root_file)?;
        let Some(Value::Sequence(old)) = compose
            .extras
            .get("include")
            .map(serde_yaml::to_value)
            .transpose()?
        else {
            bail!("{} has no includes", self.root_file.display());
        };
        let files = include::direct_includes(&self.root_file)?;

        let mut new = Vec::new();
        let mut removed = BTreeSet::new();
        for (item, files) in old.iter().zip(&files) {
            match files.first() {
                Some(file) if self.dropped.contains(file) => {
                    removed.insert(file.clone());
                }
                _ => new.push(item.clone()),
            }
        }
        // Files that are included from elsewhere are kept, but without their services.
        self.dropped = removed;

        let known: BTreeSet<_> = include::read_tree(&self.root_file)
            .files
            .into_iter()
            .collect();
        for name in self.plan.working.services.keys() {
            let file = &self.targets[name.as_str()];
            if !known.contains(file) {
                let path = file.strip_prefix(stack_path).unwrap_or(file);
                let path = Value::String(path.to_string_lossy().into_owned());
                if !new.contains(&path) {
                    new.push(path);
                }
            }
        }

        if new != old {
            self.includes = Some((Value::Sequence(old), Value::Sequence(new)));
        }
        Ok(())
    }

    fn collect(&self) -> Result<IndexMap<PathBuf, Change>> {
        let files: BTreeSet<_> = self
            .plan
            .original
            .services
            .keys()
            .filter_map(|name| self.plan.source(name))
            .chain(self.targets.values())
            .chain([&self.root_file])
            .collect();

        let mut changes = IndexMap::new();
        for file in files {
            if self.dropped.contains(file) {
                // Without the include, the parent file no longer uses it.
                if *self.layout == StackLayout::Nested {
                    changes.insert(
                        file.clone(),
                        Change {
                            content: None,
                            is_new: false,
                        },
                    );
                }
            } else if let Some(change) = self
                .file(file)
                .with_context(|| format!("Failed to update {}", file.display()))?
            {
                changes.insert(file.clone(), change);
            }
        }
        Ok(changes)
    }

    /// The new content of a file, or `None` if it stays the same.
    fn file(&self, file: &Path) -> Result<Option<Change>> {
        let is_new = !file.exists();
        let (mut text, compose) = if is_new {
            Default::default()
        } else {
            read(file)?
        };
        let is_root = file == self.root_file;

        let original = &self.plan.original;
        let working = &self.plan.working;
        let is_target = |name: &str| self.targets.get(name).is_some_and(|target| target == file);

        // Services
        let mut old_services = services(&compose.services)?;
        let mut removed = Vec::new();
        let mut changed = IndexMap::new();

        for (name, before) in &original.services {
            if self.plan.source(name).is_none_or(|source| source != file) {
                continue;
            }
            let current = self.plan.current_name(name).filter(|name| is_target(name));
            let after = current.and_then(|current| working.services.get_key_value(current));
            let before = service_value(before)?;
            let after_value = after
                .map(|(_, service)| service_value(service))
                .transpose()?;
            if current == Some(name) && after_value.as_ref() == Some(&before) {
                continue;
            }
            ensure!(
                old_services.get(name.as_str()) == Some(&before),
                "The service “{name}” was changed on disk in the meantime"
            );
            let (Some((current, after)), Some(value)) = (after, after_value) else {
                removed.push(name);
                continue;
            };
            if current != name {
                ensure!(
                    old_services.get(current.as_str()).is_none(),
                    "The file already has a service “{current}”"
                );
                text = yaml_edit::rename_key(&text, "services", name, current)?;
                old_services = old_services
                    .into_iter()
                    .map(|(key, value)| match key.as_str() == Some(name) {
                        true => (Value::from(current.as_str()), value),
                        false => (key, value),
                    })
                    .collect();
                // The check at the end only sees what is changed after this.
                ensure!(
                    services(&yaml_io::parse_compose_string(&text)?.services)? == old_services,
                    "The service “{name}” can't be renamed without affecting others"
                );
            }
            if value != before {
                changed.insert(current, (after, value));
            }
        }
        for (name, service) in &working.services {
            if is_target(name) && self.plan.origin(name).is_none() {
                ensure!(
                    old_services.get(name.as_str()).is_none(),
                    "The file already has a service “{name}”"
                );
                changed.insert(name, (service, service_value(service)?));
            }
        }

        let mut new_services = old_services.clone();
        for name in removed {
            new_services.shift_remove(name.as_str());
        }
        for (name, (_, value)) in &changed {
            new_services.insert(Value::from(name.as_str()), value.clone());
        }

        // Networks
        let old_networks = networks(&compose.networks)?;
        let mut new_networks = old_networks.clone();
        for name in compose.networks.keys() {
            match (original.networks.get(name), working.networks.get(name)) {
                (Some(_), None) => {
                    new_networks.shift_remove(name.as_str());
                }
                (Some(before), Some(after)) => {
                    let after = serde_yaml::to_value(after)?;
                    if serde_yaml::to_value(before)? != after {
                        new_networks.insert(Value::from(name.as_str()), after);
                    }
                }
                (None, _) => {}
            }
        }
        // The parent file shares its networks with the files that it includes.
        let shared = |name: &str| {
            *self.layout == StackLayout::Modular
                && (!original.networks.contains_key(name)
                    || read(&self.root_file)
                        .is_ok_and(|(_, root)| root.networks.contains_key(name)))
        };
        let referenced = changed
            .values()
            .flat_map(|(service, _)| service.networks.iter())
            .filter(|name| !shared(name));
        let added = working
            .networks
            .keys()
            .filter(|name| is_root && !original.networks.contains_key(*name))
            .filter(|_| *self.layout != StackLayout::Nested);
        for name in referenced.chain(added) {
            if let Some(network) = working.networks.get(name)
                && !new_networks.contains_key(name.as_str())
            {
                new_networks.insert(Value::from(name.as_str()), serde_yaml::to_value(network)?);
            }
        }

        let mut old = Mapping::new();
        let mut new = Mapping::new();
        if is_root && let Some((before, after)) = &self.includes {
            old.insert("include".into(), before.clone());
            new.insert("include".into(), after.clone());
        }
        // Running Docker Compose in the new folder then uses the same project as the parent file.
        if is_new
            && !is_root
            && *self.layout == StackLayout::Modular
            && let Some(name) = read(&self.root_file)?.1.extras.get("name")
        {
            new.insert("name".into(), serde_yaml::to_value(name)?);
        }
        for (key, before, after) in [
            ("services", old_services, new_services),
            ("networks", old_networks, new_networks),
        ] {
            if before == after {
                continue;
            }
            if raw(&text)?.contains_key(key) {
                old.insert(key.into(), Value::Mapping(before));
            }
            if key == "services" || !after.is_empty() {
                new.insert(key.into(), Value::Mapping(after));
            }
        }

        let edited = yaml_edit::edit(&text, &old, &new)?;
        verify(&text, &edited, &old, &new)?;

        let is_same = !is_new && read(file)?.0 == edited;
        Ok((!is_same && !edited.is_empty()).then_some(Change {
            content: Some(edited),
            is_new,
        }))
    }
}

/// Makes sure that the edited text has exactly the requested changes.
fn verify(before: &str, after: &str, old: &Mapping, new: &Mapping) -> Result<()> {
    let message = "The change can't be made without affecting other parts of the file";
    let (raw_before, raw_after) = (raw(before)?, raw(after).context(message)?);

    let is_edited = |key: &Value| old.contains_key(key) || new.contains_key(key);
    let others = |mapping: &Mapping| -> Mapping {
        mapping
            .iter()
            .filter(|(key, _)| !is_edited(key))
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect()
    };
    ensure!(others(&raw_before) == others(&raw_after), message);

    let compose = yaml_io::parse_compose_string(after).context(message)?;
    for (key, expected) in new {
        let actual = match key.as_str() {
            Some("services") => Value::Mapping(services(&compose.services)?),
            Some("networks") => Value::Mapping(networks(&compose.networks)?),
            _ => raw_after.get(key).cloned().unwrap_or_default(),
        };
        ensure!(actual == *expected, message);
    }
    Ok(())
}

fn read(file: &Path) -> Result<(String, yaml_io::ComposeFile)> {
    let text =
        fs::read_to_string(file).with_context(|| format!("Failed to read {}", file.display()))?;
    let compose = yaml_io::parse_compose_string(&text)
        .with_context(|| format!("Failed to read {}", file.display()))?;
    Ok((text, compose))
}

fn raw(text: &str) -> Result<Mapping> {
    Ok(serde_yaml::from_str::<Option<Mapping>>(text)?.unwrap_or_default())
}

fn services(services: &IndexMap<String, ComposeService>) -> Result<Mapping> {
    services
        .iter()
        .map(|(name, service)| Ok((Value::from(name.as_str()), service_value(service)?)))
        .collect()
}

fn service_value(service: &ComposeService) -> Result<Value> {
    let mut value = serde_yaml::to_value(service)?;
    if let Value::Mapping(service) = &mut value
        && service.get("image").is_some_and(Value::is_null)
    {
        service.shift_remove("image");
    }
    Ok(value)
}

fn networks(networks: &IndexMap<String, Network>) -> Result<Mapping> {
    networks
        .iter()
        .map(|(name, network)| Ok((Value::from(name.as_str()), serde_yaml::to_value(network)?)))
        .collect()
}

/// Whether Docker Compose accepts the name. It is also used for the folder.
pub fn is_valid_name(name: &str) -> bool {
    !name.starts_with('.')
        && !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compose::plan::ServiceEdit;

    struct Fixture {
        _tmp: tempfile::TempDir,
        path: PathBuf,
        layout: StackLayout,
        plan: PlanState,
    }

    impl Fixture {
        fn new(files: &[(&str, &str)]) -> Self {
            let tmp = tempfile::TempDir::new().unwrap();
            let path = tmp.path().join("stack");
            for (file, content) in files {
                let file = path.join(file);
                fs::create_dir_all(file.parent().unwrap()).unwrap();
                fs::write(file, content).unwrap();
            }
            let stack = discovery::scan_stack(&path).unwrap();
            assert_eq!(stack.error, None);
            Self {
                _tmp: tmp,
                path,
                layout: stack.layout.clone(),
                plan: PlanState::from_stack(&stack),
            }
        }

        fn modify(&mut self, name: &str, f: impl FnOnce(&mut ComposeService)) {
            f(self.plan.get_service_mut(name).unwrap());
        }

        fn add(&mut self, name: &str) {
            let mut service = ComposeService::new(name, "new");
            service.networks = super::super::syntax::Names::List(vec!["proxy".to_owned()]);
            self.plan
                .apply_edit(ServiceEdit::Add(name.to_owned(), service));
        }

        fn write(&self) -> Result<Vec<String>> {
            let options = DeployOptions::default();
            let files = write_to_disk(&self.path, &self.layout, &self.plan, &options)?;
            let relative = |file: &PathBuf| {
                let file = file.strip_prefix(&self.path).unwrap();
                file.to_str().unwrap().to_owned()
            };
            Ok(files.iter().map(relative).collect())
        }

        fn read(&self, file: &str) -> String {
            fs::read_to_string(self.path.join(file)).unwrap()
        }
    }

    const WEB: &str = "\
# My web server
services:
  web: # public
    image: nginx:1 # pinned
    ports:
      - 80:80 # http
    networks: [proxy]
networks:
  proxy: { external: true } # by Traefik
volumes:
  data:
";
    const DB: &str = "services:\n  db: { image: postgres }\n";

    #[test]
    fn test_unchanged_plan_writes_nothing() {
        let stack = Fixture::new(&[("web/compose.yml", WEB), ("db/compose.yml", DB)]);
        assert!(stack.write().unwrap().is_empty());
        assert!(!stack.path.join(".stacks-backups").exists());
    }

    #[test]
    fn test_changes_go_to_the_file_of_the_service() {
        // Neither of these names is the default one.
        for (file, parent) in [
            ("compose.yaml", None),
            ("frontend/docker-compose.yml", None),
            ("frontend/app.yml", Some("include: [frontend/app.yml]")),
        ] {
            let mut files = vec![(file, WEB)];
            files.extend(parent.map(|parent| ("compose.yml", parent)));
            let mut stack = Fixture::new(&files);
            stack.modify("web", |web| {
                web.image = Some("nginx:2".to_owned());
                web.add_port("443", "443");
            });

            assert_eq!(stack.write().unwrap(), [file]);
            assert_eq!(
                stack.read(file),
                WEB.replace("nginx:1", "nginx:2")
                    .replace("# http\n", "# http\n      - \"443:443\"\n")
            );
            let backups = backup::list_snapshots(&stack.path).unwrap();
            assert_eq!(fs::read_to_string(backups[0].join(file)).unwrap(), WEB);
        }
    }

    #[test]
    fn test_add_and_remove_in_modular_stack() {
        let parent = "# Parent\ninclude:\n  - web/compose.yml # w\n  - db/compose.yml # d\n";
        let mut stack = Fixture::new(&[
            ("compose.yml", parent),
            ("web/compose.yml", WEB),
            ("db/compose.yml", DB),
        ]);
        stack.add("cache");
        stack.plan.apply_edit(ServiceEdit::Remove("db".to_owned()));

        assert_eq!(stack.write().unwrap(), ["cache/compose.yml", "compose.yml"]);
        assert_eq!(
            stack.read("compose.yml"),
            "# Parent\ninclude:\n  - web/compose.yml # w\n  - cache/compose.yml # d\n"
        );
        // The folder of the removed service stays.
        assert_eq!(stack.read("db/compose.yml"), DB);
        assert!(stack.read("cache/compose.yml").contains("external: true"));
        assert!(stack.path.join("cache/appdata").is_dir());

        let names: Vec<_> = discovery::scan_stack(&stack.path)
            .unwrap()
            .services
            .into_iter()
            .map(|service| service.name)
            .collect();
        assert_eq!(names, ["web", "cache"]);
    }

    #[test]
    fn test_new_folder_gets_the_name_of_the_project() {
        let mut stack = Fixture::new(&[
            ("compose.yml", "name: own\ninclude: [db/compose.yml]\n"),
            ("db/compose.yml", DB),
        ]);
        stack.plan.apply_edit(ServiceEdit::Add(
            "web".to_owned(),
            ComposeService::new("web", "x"),
        ));
        stack.write().unwrap();
        assert_eq!(
            stack.read("web/compose.yml"),
            "name: own\nservices:\n  web:\n    image: x\n    restart: unless-stopped\n"
        );
    }

    #[test]
    fn test_preview() {
        let mut stack = Fixture::new(&[("web/compose.yml", WEB), ("db/compose.yaml", DB)]);
        let preview = |stack: &Fixture| preview(&stack.path, &stack.layout, &stack.plan).unwrap();
        assert_eq!(preview(&stack), "");

        stack.modify("web", |web| web.image = Some("nginx:2".to_owned()));
        stack.plan.apply_edit(ServiceEdit::Remove("db".to_owned()));
        stack.add("cache");

        let diff = preview(&stack);
        for part in [
            "--- a/web/compose.yml\n+++ b/web/compose.yml\n",
            "-    image: nginx:1 # pinned\n+    image: nginx:2 # pinned\n",
            "--- a/db/compose.yaml\n+++ /dev/null\n",
            "--- /dev/null\n+++ b/cache/compose.yml\n",
        ] {
            assert!(diff.contains(part), "{part} is missing in:\n{diff}");
        }
        // Nothing was written.
        assert_eq!(stack.read("web/compose.yml"), WEB);
        assert!(!stack.path.join("cache").exists());
    }

    #[test]
    fn test_add_and_remove_in_nested_stack() {
        let mut stack = Fixture::new(&[("web/compose.yml", WEB), ("db/compose.yaml", DB)]);
        stack.add("cache");
        stack.plan.apply_edit(ServiceEdit::Remove("db".to_owned()));

        assert_eq!(
            stack.write().unwrap(),
            ["cache/compose.yml", "db/compose.yaml"]
        );
        assert!(!stack.path.join("db/compose.yaml").exists());
        assert!(stack.path.join("db").exists());
    }

    #[test]
    fn test_shared_networks_go_to_the_parent_file() {
        let mut stack = Fixture::new(&[
            ("compose.yml", "include:\n  - db/compose.yml\n"),
            ("db/compose.yml", DB),
        ]);
        stack
            .plan
            .add_network("proxy".to_owned(), Network::external("proxy"));
        stack.modify("db", |db| {
            db.networks = super::super::syntax::Names::List(vec!["proxy".to_owned()]);
        });

        assert_eq!(stack.write().unwrap(), ["compose.yml", "db/compose.yml"]);
        assert_eq!(
            stack.read("compose.yml"),
            "include:\n  - db/compose.yml\nnetworks:\n  proxy:\n    external: true\n"
        );
        assert!(!stack.read("db/compose.yml").contains("external"));
    }

    #[test]
    fn test_connect_folders_with_traefik() {
        use crate::compose::form::ServiceForm;
        use crate::compose::traefik::Route;

        let web = "services:\n  web: # w\n    image: x\n    ports: [80]\n";
        let mut stack = Fixture::new(&[
            (
                "compose.yml",
                "include: [traefik/compose.yml, web/compose.yml]\n",
            ),
            (
                "traefik/compose.yml",
                "services:\n  traefik:\n    image: traefik:v3 # t\n",
            ),
            ("web/compose.yml", web),
        ]);
        stack
            .plan
            .add_network("proxy".to_owned(), Network::new("proxy"));
        let service = stack.plan.get_service("web").unwrap().clone();
        let mut form = ServiceForm::from(&service);
        form.networks.push("proxy".to_owned());
        form.route = Some(Route {
            host: "web.localhost".to_owned(),
            network: Some(stack.plan.docker_network_name("proxy")),
            ..Route::suggest(&stack.plan, "web", &form.ports, true)
        });
        let service = form.apply(&service).unwrap();
        stack
            .plan
            .apply_edit(ServiceEdit::Modify("web".to_owned(), service));
        stack.plan.connect_traefik("proxy");
        stack.write().unwrap();

        assert_eq!(
            stack.read("compose.yml"),
            "include: [traefik/compose.yml, web/compose.yml]\n\
             networks:\n  proxy:\n    driver: bridge\n"
        );
        let networks = "    networks:\n      - default\n      - proxy\n";
        assert_eq!(
            stack.read("traefik/compose.yml"),
            format!("services:\n  traefik:\n    image: traefik:v3 # t\n{networks}")
        );
        let labels = "    labels:
      traefik.enable: \"true\"
      traefik.docker.network: ${COMPOSE_PROJECT_NAME}_proxy
      traefik.http.routers.web.rule: Host(`web.localhost`)
      traefik.http.services.web.loadbalancer.server.port: \"80\"
";
        assert_eq!(
            stack.read("web/compose.yml"),
            format!("{web}{labels}{networks}")
        );
    }

    #[test]
    fn test_rename_keeps_comments() {
        let mut stack = Fixture::new(&[("compose.yml", WEB)]);
        stack.plan.rename("web", "www").unwrap();
        stack.write().unwrap();
        assert_eq!(stack.read("compose.yml"), WEB.replace("web:", "www:"));

        // Also together with other changes.
        let mut stack = Fixture::new(&[("compose.yml", WEB)]);
        stack.plan.rename("web", "www").unwrap();
        stack.modify("www", |www| www.image = Some("nginx:2".to_owned()));
        stack.write().unwrap();
        assert_eq!(
            stack.read("compose.yml"),
            WEB.replace("web:", "www:").replace("nginx:1", "nginx:2")
        );
    }

    #[test]
    fn test_rename_across_files() {
        let parent = "include: [web/compose.yml, db/compose.yml]\n";
        let web = "services:\n  web:\n    image: x\n    depends_on: # first\n      - db # sql\n";
        let mut stack = Fixture::new(&[
            ("compose.yml", parent),
            ("web/compose.yml", web),
            ("db/compose.yml", "services:\n  db: # d\n    image: y\n"),
        ]);
        stack.plan.rename("db", "pg").unwrap();

        // The folder keeps its name, because the data is in there.
        assert_eq!(
            stack.write().unwrap(),
            ["db/compose.yml", "web/compose.yml"]
        );
        assert_eq!(
            stack.read("db/compose.yml"),
            "services:\n  pg: # d\n    image: y\n"
        );
        assert_eq!(
            stack.read("web/compose.yml"),
            web.replace("- db #", "- pg #")
        );
        assert_eq!(discovery::scan_stack(&stack.path).unwrap().error, None);
    }

    #[test]
    fn test_unsafe_changes_are_refused() {
        // The other service uses the same YAML anchor.
        let anchor = "services:\n  a:\n    image: x\n    labels: &l\n      k: v\n  \
                      b:\n    image: x\n    labels: *l\n";
        let mut stack = Fixture::new(&[("compose.yml", anchor)]);
        stack.modify("a", |a| a.add_label("k", "changed"));
        assert!(stack.write().is_err());
        assert_eq!(stack.read("compose.yml"), anchor);

        // Someone else edited the service.
        let mut stack = Fixture::new(&[("compose.yml", WEB)]);
        stack.modify("web", |web| web.image = Some("mine".to_owned()));
        let theirs = WEB.replace("nginx:1", "theirs");
        fs::write(stack.path.join("compose.yml"), &theirs).unwrap();
        assert!(stack.write().is_err());
        assert_eq!(stack.read("compose.yml"), theirs);

        // Other stacks may use the file, too.
        let mut stack = Fixture::new(&[
            ("compose.yml", "include: [../shared.yml]"),
            ("../stack/../shared.yml", DB),
        ]);
        stack.modify("db", |db| db.image = Some("mine".to_owned()));
        assert!(stack.write().is_err());
        assert_eq!(stack.read("../shared.yml"), DB);

        let mut stack = Fixture::new(&[("db/compose.yml", DB)]);
        stack.add("../evil");
        assert!(stack.write().is_err());
    }
}
