//! Creates stacks with one folder per service, and the parent compose file of existing ones.

use std::collections::BTreeMap;
use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::path::PathBuf;

use anyhow::Context;
use anyhow::Result;
use anyhow::ensure;
use indexmap::IndexMap;
use serde_json::Value;

use super::backup;
use super::cli;
use super::deploy::Change;
use super::deploy::is_valid_name;
use super::deploy::write_files;
use super::discovery;
use super::models::StackLayout;
use super::yaml_edit;
use super::yaml_io;

/// Creates a stack without services in a new folder, and returns the path of that.
///
/// Its parent file is ready for the services, which get a folder of their own when they are added.
pub fn create_stack(root_path: &Path, name: &str) -> Result<PathBuf> {
    ensure!(!name.is_empty(), "The stack needs a name");
    ensure!(
        is_valid_name(name),
        "The name may only have letters, digits, “.”, “_” and “-”"
    );
    let stack_path = root_path.join(name);
    let project = cli::project_name(&stack_path).context("The name needs a letter or a digit")?;
    ensure!(
        !stack_path.exists(),
        "The folder “{name}” already exists in {}",
        root_path.display()
    );
    if let Some(other) = find_project(root_path, &project) {
        anyhow::bail!("The stack “{other}” already uses the Docker project “{project}”");
    }

    fs::create_dir_all(root_path)
        .and_then(|()| fs::create_dir(&stack_path))
        .with_context(|| format!("Failed to create {}", stack_path.display()))?;
    let file = stack_path.join("compose.yml");
    if let Err(e) = fs::write(&file, parent_content(project, Vec::new())) {
        // Without the file, the folder would only be in the way of another attempt.
        let _ = fs::remove_file(&file);
        let _ = fs::remove_dir(&stack_path);
        return Err(e).with_context(|| format!("Failed to write {}", file.display()));
    }
    Ok(stack_path)
}

/// The folder of a stack that runs as the Docker project.
///
/// Docker Compose would take the containers of one stack for those of the other.
fn find_project(root_path: &Path, project: &str) -> Option<String> {
    fs::read_dir(root_path).ok()?.flatten().find_map(|entry| {
        let path = entry.path();
        let files = discovery::list_compose_files(&path, &discovery::detect_layout(&path));
        let is_used = files.iter().any(|file| {
            let name = fs::read_to_string(file)
                .ok()
                .and_then(|text| yaml_io::parse_compose_string(&text).ok())
                .and_then(|compose| Some(compose.extras.get("name")?.as_str()?.to_owned()))
                .or_else(|| cli::project_name(&path));
            name.as_deref() == Some(project)
        });
        is_used.then(|| entry.file_name().to_string_lossy().into_owned())
    })
}

fn parent_content(project: String, includes: Vec<serde_yaml::Value>) -> String {
    let mut parent = serde_yaml::Mapping::new();
    parent.insert("name".into(), project.into());
    parent.insert("include".into(), serde_yaml::Value::Sequence(includes));
    yaml_edit::render(&parent.into())
}

/// Creates a compose file that includes those of all service folders, and returns its path.
///
/// The folders' own files get the name of the project, so that running Docker Compose in one of
/// them uses the same containers as the parent file.
///
/// `projects` maps the directories that already have containers to the project of those. The names
/// of containers and volumes depend on it, so all folders must agree on one.
pub fn create_parent_file(
    stack_path: &Path,
    projects: &HashMap<PathBuf, String>,
) -> Result<PathBuf> {
    ensure!(
        discovery::detect_layout(stack_path) == StackLayout::Nested,
        "The stack already has a parent file"
    );
    let stack = discovery::scan_stack(stack_path)?;
    if let Some(error) = stack.error {
        anyhow::bail!("{error}");
    }

    let mut files = Vec::new();
    for path in discovery::list_compose_files(stack_path, &StackLayout::Nested) {
        let text = fs::read_to_string(&path)?;
        let compose = yaml_io::parse_compose_string(&text)?;
        let folder = path
            .parent()
            .and_then(|dir| dir.file_name())
            .context("The compose file has no folder")?
            .to_string_lossy()
            .into_owned();
        files.push((path, folder, text, compose));
    }
    ensure!(!files.is_empty(), "The stack has no service folders");

    let conflicts = conflicts(&files.iter().map(|(_, f, _, c)| (f, c)).collect::<Vec<_>>());
    ensure!(conflicts.is_empty(), "{}", conflicts.join("; "));

    let default = cli::project_name(stack_path).context("The folder name can't be a project")?;
    let mut names: BTreeMap<String, Vec<&str>> = BTreeMap::new();
    for (path, folder, _, compose) in &files {
        let running = path.parent().and_then(|dir| projects.get(dir)).cloned();
        let own = compose.extras.get("name").and_then(Value::as_str);
        let name = running
            .or(own.map(str::to_owned))
            .unwrap_or_else(|| default.clone());
        names.entry(name).or_default().push(folder);
    }
    ensure!(
        names.len() == 1,
        "{}: {}",
        if projects.is_empty() {
            "The folders have different project names"
        } else {
            "Stop the stack first, because its folders run as different projects"
        },
        names
            .iter()
            .map(|(name, folders)| format!("“{name}” ({})", folders.join(", ")))
            .collect::<Vec<_>>()
            .join(", ")
    );
    let name = names.into_keys().next().unwrap_or(default);

    let mut changes = IndexMap::new();
    let mut includes = Vec::new();
    for (path, _, text, compose) in files {
        let relative = path.strip_prefix(stack_path)?.to_string_lossy();
        // Variables are replaced in the paths of includes.
        includes.push(relative.replace('$', "$$").into());

        if compose.extras.get("name").and_then(Value::as_str) != Some(name.as_str()) {
            let content = yaml_edit::set_top_level(&text, "name", &name)?;
            yaml_io::parse_compose_string(&content)
                .with_context(|| format!("Failed to add the name to {relative}"))?;
            changes.insert(
                path,
                Change {
                    content: Some(content),
                    is_new: false,
                },
            );
        }
    }

    let parent_file = stack_path.join("compose.yml");
    changes.insert(
        parent_file.clone(),
        Change {
            content: Some(parent_content(name, includes)),
            is_new: true,
        },
    );

    backup::create_snapshot(stack_path).context("Failed to create a backup")?;
    write_files(stack_path, &changes)?;
    Ok(parent_file)
}

/// Names that several folders use for different things. Docker Compose would silently merge them.
fn conflicts(files: &[(&String, &yaml_io::ComposeFile)]) -> Vec<String> {
    let mut conflicts = Vec::new();
    let mut check = |kind: &str, names: Vec<(&str, &str, Option<&Value>)>| {
        let mut known: HashMap<&str, (&str, Option<&Value>)> = HashMap::new();
        for (name, folder, shared) in names {
            match known.get(name) {
                // Something that exists outside of the stack is the same in all folders.
                Some((_, other)) if shared.is_some() && *other == shared => {}
                Some((other, _)) => conflicts.push(format!(
                    "{other} and {folder} both have a {kind} named “{name}”"
                )),
                None => {
                    known.insert(name, (folder, shared));
                }
            }
        }
    };

    let services = files.iter().flat_map(|(folder, compose)| {
        let names = compose.services.keys();
        names.map(|name| (name.as_str(), folder.as_str(), None))
    });
    check("service", services.collect());

    for (kind, key) in [
        ("volume", "volumes"),
        ("config", "configs"),
        ("secret", "secrets"),
    ] {
        let names = files.iter().flat_map(|(folder, compose)| {
            let names = compose.extras.get(key).and_then(Value::as_object);
            names.into_iter().flatten().map(|(name, value)| {
                let is_external = value
                    .get("external")
                    .is_some_and(|e| *e != Value::Bool(false));
                let shared = is_external || value.get("name").is_some();
                (name.as_str(), folder.as_str(), shared.then_some(value))
            })
        });
        check(kind, names.collect());
    }
    conflicts
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stack(files: &[(&str, &str)]) -> tempfile::TempDir {
        let tmp = tempfile::TempDir::with_prefix("Stack").unwrap();
        for (file, content) in files {
            let file = tmp.path().join(file);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, content).unwrap();
        }
        tmp
    }

    #[test]
    fn test_create_parent_file() {
        let tmp = stack(&[
            (
                "web/compose.yaml",
                "# Web\nservices:\n  web: { image: x } # w\nvolumes: { data: { external: true } }\n",
            ),
            (
                "db/compose.yml",
                "services: { db: { image: x } }\nvolumes: { data: { external: true } }\n",
            ),
        ]);
        let projects = HashMap::new();
        let name = cli::project_name(tmp.path()).unwrap();

        let file = create_parent_file(tmp.path(), &projects).unwrap();
        assert_eq!(
            fs::read_to_string(file).unwrap(),
            format!("name: {name}\ninclude:\n  - db/compose.yml\n  - web/compose.yaml\n")
        );
        let web = fs::read_to_string(tmp.path().join("web/compose.yaml")).unwrap();
        assert!(web.starts_with(&format!(
            "# Web\nname: {name}\nservices:\n  web: {{ image: x }} # w\n"
        )));

        let stack = discovery::scan_stack(tmp.path()).unwrap();
        assert_eq!(stack.layout, StackLayout::Modular);
        assert_eq!(stack.error, None);
        assert_eq!(stack.services.len(), 2);

        assert!(create_parent_file(tmp.path(), &projects).is_err());
    }

    #[test]
    fn test_create_stack() {
        use crate::compose::deploy;
        use crate::compose::models::ComposeService;
        use crate::compose::plan::PlanState;
        use crate::compose::plan::ServiceEdit;

        let tmp = tempfile::TempDir::new().unwrap();
        // The folder for the stacks may not exist yet.
        let root = tmp.path().join("docker-stacks");
        let path = create_stack(&root, "My.Stack").unwrap();
        let parent = || fs::read_to_string(path.join("compose.yml")).unwrap();
        assert_eq!(parent(), "name: mystack\ninclude: []\n");

        // Services can be added and removed, down to the last one.
        let edit = |edits: Vec<ServiceEdit>| {
            let stack = discovery::scan_stack(&path).unwrap();
            assert_eq!(stack.layout, StackLayout::Modular);
            assert_eq!(stack.error, None);
            let mut plan = PlanState::from_stack(&stack);
            edits.into_iter().for_each(|edit| plan.apply_edit(edit));
            let options = deploy::DeployOptions::default();
            deploy::write_to_disk(&path, &stack.layout, &plan, &options).unwrap();
        };
        let add = |name: &str| ServiceEdit::Add(name.to_owned(), ComposeService::new(name, "x"));
        let remove = |name: &str| ServiceEdit::Remove(name.to_owned());

        edit(vec![add("web"), add("db")]);
        assert_eq!(
            parent(),
            "name: mystack\ninclude:\n  - web/compose.yml\n  - db/compose.yml\n"
        );
        let web = fs::read_to_string(path.join("web/compose.yml")).unwrap();
        assert!(
            web.starts_with("name: mystack\nservices:\n  web:\n"),
            "{web}"
        );

        edit(vec![remove("web"), remove("db")]);
        assert_eq!(parent(), "name: mystack\ninclude: []\n");
        // The folders of the removed ones stay, so their names are still taken.
        edit(vec![add("cache")]);
        assert_eq!(parent(), "name: mystack\ninclude:\n  - cache/compose.yml\n");
    }

    #[test]
    fn test_create_stack_refuses_names() {
        let tmp = stack(&[
            ("web/compose.yml", "services: {}"),
            ("other/compose.yml", "name: blog\nservices: {}"),
            ("nested/a/compose.yml", "services: {}"),
            ("data/file", ""),
        ]);
        for (name, error) in [
            ("", "needs a name"),
            ("a/b", "may only have"),
            ("..", "may only have"),
            ("_", "needs a letter"),
            ("data", "already exists"),
            ("Web", "“web” already uses"),
            ("blog", "“other” already uses"),
            ("NESTED", "“nested” already uses"),
        ] {
            let e = create_stack(tmp.path(), name).unwrap_err().to_string();
            assert!(e.contains(error), "{name}: {e}");
        }
        assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 4);
        create_stack(tmp.path(), "new").unwrap();
    }

    #[test]
    fn test_conflicts_are_refused() {
        let tmp = stack(&[
            (
                "a/compose.yml",
                "services: { db: { image: x } }\nvolumes: { data: }",
            ),
            (
                "b/compose.yml",
                "services: { db: { image: x } }\nvolumes: { data: }",
            ),
        ]);
        let error = create_parent_file(tmp.path(), &HashMap::new()).unwrap_err();
        assert_eq!(
            error.to_string(),
            "a and b both have a service named “db”; a and b both have a volume named “data”"
        );
        assert!(!tmp.path().join("compose.yml").exists());
    }

    #[test]
    fn test_projects_must_agree() {
        let tmp = stack(&[
            ("a/compose.yml", "services: { a: { image: x } }"),
            ("b/compose.yml", "name: own\nservices: { b: { image: x } }"),
        ]);
        let mut projects = HashMap::from([(tmp.path().join("a"), "a".to_owned())]);
        let error = create_parent_file(tmp.path(), &projects).unwrap_err();
        assert!(error.to_string().ends_with("“a” (a), “own” (b)"), "{error}");

        // The project of existing containers is kept.
        projects.insert(tmp.path().join("a"), "own".to_owned());
        let file = create_parent_file(tmp.path(), &projects).unwrap();
        assert!(fs::read_to_string(file).unwrap().starts_with("name: own\n"));
    }
}
