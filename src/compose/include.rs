//! Follows the `include` element, with which a parent compose file imports those of its services.
//!
//! See <https://docs.docker.com/reference/compose-file/include/>.

use std::collections::HashMap;
use std::fs;
use std::path::Component;
use std::path::Path;
use std::path::PathBuf;

use anyhow::Context;
use anyhow::Result;
use anyhow::bail;
use serde::Deserialize;

use super::models::ComposeService;
use super::models::Network;
use super::yaml_io;

/// A compose file together with everything that it includes, directly or not.
#[derive(Debug, Default)]
pub struct Tree {
    /// All files that could be found, starting with the including one.
    pub files: Vec<PathBuf>,
    pub services: Vec<ComposeService>,
    pub networks: Vec<Network>,
    /// What is wrong with which file.
    pub errors: Vec<(PathBuf, String)>,
}

/// An item of the `include` element.
#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum Include {
    Short(String),
    Long {
        path: OneOrMany,
        project_directory: Option<String>,
        env_file: Option<OneOrMany>,
    },
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum OneOrMany {
    One(String),
    Many(Vec<String>),
}

impl OneOrMany {
    fn into_vec(self) -> Vec<String> {
        match self {
            Self::One(item) => vec![item],
            Self::Many(items) => items,
        }
    }
}

type Env = HashMap<String, String>;

/// Reads a compose file and everything that it includes.
pub fn read_tree(compose_file: &Path) -> Tree {
    let mut tree = Tree::default();
    let dir = compose_file.parent().unwrap_or(Path::new(""));
    let env = with_env_files(&std::env::vars().collect(), &[dir.join(".env")]);
    read_into(&mut tree, compose_file, dir, &env, &mut Vec::new());
    tree
}

/// Whether the compose file is meant to include others. There may be none yet.
pub fn has_includes(compose_file: &Path) -> bool {
    fs::read_to_string(compose_file)
        .ok()
        .and_then(|content| serde_yaml::from_str::<serde_yaml::Value>(&content).ok())
        .is_some_and(|compose| compose.get("include").is_some_and(|i| i.is_sequence()))
}

/// The files behind every item of the `include` element of a compose file, in order.
///
/// An item is empty if its files can't be determined.
pub(super) fn direct_includes(compose_file: &Path) -> Result<Vec<Vec<PathBuf>>> {
    let compose = yaml_io::parse_compose_string(&fs::read_to_string(compose_file)?)?;
    let dir = compose_file.parent().unwrap_or(Path::new(""));
    let env = with_env_files(&std::env::vars().collect(), &[dir.join(".env")]);
    Ok(parse_includes(&compose)?
        .into_iter()
        .map(|include| {
            resolve(include, dir, &env)
                .map(|resolved| resolved.files)
                .unwrap_or_default()
        })
        .collect())
}

fn parse_includes(compose: &yaml_io::ComposeFile) -> Result<Vec<Include>> {
    match compose.extras.get("include") {
        None | Some(serde_json::Value::Null) => Ok(Vec::new()),
        Some(include) => Vec::deserialize(include).context("invalid include"),
    }
}

fn read_into(
    tree: &mut Tree,
    file: &Path,
    project_dir: &Path,
    env: &Env,
    ancestors: &mut Vec<PathBuf>,
) {
    if ancestors.iter().any(|ancestor| ancestor == file) {
        tree.errors
            .push((file.to_owned(), "the file includes itself".to_owned()));
        return;
    }
    // Docker Compose accepts the same file more than once.
    if tree.files.iter().any(|known| known == file) {
        return;
    }

    let compose = match fs::read_to_string(file)
        .map_err(anyhow::Error::from)
        .and_then(|content| yaml_io::parse_compose_string(&content))
    {
        Ok(compose) => compose,
        Err(e) => {
            tree.errors.push((file.to_owned(), e.to_string()));
            return;
        }
    };
    tree.files.push(file.to_owned());

    let includes = parse_includes(&compose).unwrap_or_else(|e| {
        tree.errors.push((file.to_owned(), format!("{e:#}")));
        Vec::new()
    });

    for (name, mut service) in compose.services {
        // Docker Compose doesn't complain, but silently leaves one of them out.
        if let Some(other) = tree.services.iter().find(|service| service.name == name) {
            let other = other.compose_file.as_deref().unwrap_or(Path::new(""));
            let error = format!(
                "service “{name}” is already defined in {}",
                relative(other, file).display()
            );
            tree.errors.push((file.to_owned(), error));
            continue;
        }
        service.name = name;
        service.compose_file = Some(file.to_owned());
        tree.services.push(service);
    }

    for (name, mut network) in compose.networks {
        if let Some(other) = tree.networks.iter().find(|network| network.name == name) {
            // Sharing a network is fine, but Docker Compose merges the two definitions.
            if other.is_external() != network.is_external() {
                let error = format!("network “{name}” is external in some files, but not in all");
                tree.errors.push((file.to_owned(), error));
            }
            continue;
        }
        network.name = name;
        tree.networks.push(network);
    }

    ancestors.push(file.to_owned());
    for include in includes {
        match resolve(include, project_dir, env) {
            Ok(resolved) => {
                let mut files = resolved.files.iter();
                if let Some(first) = files.next() {
                    read_into(tree, first, &resolved.project_dir, &resolved.env, ancestors);
                }
                // The others override parts of the first and don't add services of their own.
                for file in files {
                    if file.exists() {
                        tree.files.push(file.clone());
                    } else {
                        tree.errors
                            .push((file.clone(), "the file doesn't exist".to_owned()));
                    }
                }
            }
            Err(e) => tree.errors.push((file.to_owned(), format!("{e:#}"))),
        }
    }
    ancestors.pop();
}

struct Resolved {
    files: Vec<PathBuf>,
    /// The directory that relative paths in the files are based on.
    project_dir: PathBuf,
    env: Env,
}

fn resolve(include: Include, base: &Path, env: &Env) -> Result<Resolved> {
    let (paths, project_dir, env_files) = match include {
        Include::Short(path) => (vec![path], None, None),
        Include::Long {
            path,
            project_directory,
            env_file,
        } => (path.into_vec(), project_directory, env_file),
    };

    let resolve_path = |path: &str| -> Result<PathBuf> {
        let path = interpolate(path, env)?;
        if path.contains("://") || path.starts_with("oci:") || path.starts_with("git@") {
            bail!("“{path}” is not a local file, which isn't supported");
        }
        Ok(normalize(&base.join(path)))
    };

    let files = paths
        .iter()
        .map(|path| resolve_path(path))
        .collect::<Result<Vec<_>>>()?;
    let project_dir = match project_dir {
        Some(dir) => resolve_path(&dir)?,
        None => files
            .first()
            .and_then(|file| file.parent())
            .context("an include has no path")?
            .to_owned(),
    };
    let env_files = match env_files {
        Some(files) => files
            .into_vec()
            .iter()
            .map(|file| resolve_path(file))
            .collect::<Result<Vec<_>>>()?,
        None => vec![project_dir.join(".env")],
    };

    Ok(Resolved {
        files,
        project_dir,
        env: with_env_files(env, &env_files),
    })
}

/// Adds the variables of env files. Those that are already set take precedence.
fn with_env_files(env: &Env, files: &[PathBuf]) -> Env {
    let mut added = Env::new();
    for content in files
        .iter()
        .filter_map(|file| fs::read_to_string(file).ok())
    {
        added.extend(content.lines().filter_map(|line| {
            let line = line.trim();
            let line = line.strip_prefix("export ").unwrap_or(line);
            let (key, value) = line.split_once('=').filter(|_| !line.starts_with('#'))?;
            let value = value.trim();
            let value = ['"', '\'']
                .into_iter()
                .find_map(|quote| value.strip_prefix(quote)?.split(quote).next())
                .unwrap_or_else(|| value.split(" #").next().unwrap_or_default().trim_end());
            Some((key.trim().to_owned(), value.to_owned()))
        }));
    }
    added.extend(env.clone());
    added
}

/// Replaces `$NAME`, `${NAME}`, `${NAME-default}` and `${NAME:-default}`.
fn interpolate(text: &str, env: &Env) -> Result<String> {
    let mut result = String::new();
    let mut rest = text;

    while let Some((before, after)) = rest.split_once('$') {
        result.push_str(before);

        if let Some(after) = after.strip_prefix('$') {
            result.push('$');
            rest = after;
            continue;
        }

        let (expression, after) = match after.strip_prefix('{') {
            Some(after) => after
                .split_once('}')
                .with_context(|| format!("“{text}” has an unclosed variable"))?,
            None => after.split_at(name_len(after)),
        };
        let (name, modifier) = expression.split_at(name_len(expression));
        let value = env.get(name);

        match (value, modifier) {
            (Some(value), "") => result.push_str(value),
            (None, "") => bail!("“{text}” uses the variable “{name}”, which isn't set"),
            (value, modifier) => {
                if let Some(default) = modifier.strip_prefix(":-") {
                    let value = value.filter(|value| !value.is_empty());
                    result.push_str(value.map_or(default, String::as_str));
                } else if let Some(default) = modifier.strip_prefix('-') {
                    result.push_str(value.map_or(default, String::as_str));
                } else {
                    bail!("the variable in “{text}” isn't supported");
                }
            }
        }
        rest = after;
    }

    result.push_str(rest);
    Ok(result)
}

fn name_len(text: &str) -> usize {
    text.find(|c: char| !c.is_ascii_alphanumeric() && c != '_')
        .unwrap_or(text.len())
}

/// Resolves `.` and `..` without following symbolic links, like Docker Compose does.
fn normalize(path: &Path) -> PathBuf {
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir if normalized.file_name().is_some() => {
                normalized.pop();
            }
            component => normalized.push(component),
        }
    }
    normalized
}

/// Shortens a path for messages about a neighboring file.
fn relative<'a>(path: &'a Path, neighbor: &Path) -> &'a Path {
    neighbor
        .ancestors()
        .skip(1)
        .filter(|dir| dir.file_name().is_some())
        .find_map(|dir| path.strip_prefix(dir).ok())
        .unwrap_or(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(dir: &Path, file: &str, content: &str) {
        let path = dir.join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }

    fn names(tree: &Tree) -> Vec<&str> {
        tree.services.iter().map(|s| s.name.as_str()).collect()
    }

    #[test]
    fn test_all_notations() {
        let tmp = tempfile::TempDir::new().unwrap();
        let dir = tmp.path();
        write(
            dir,
            "compose.yml",
            r#"
include:
  - a/compose.yml
  - path: [b/compose.yml, ./b/../b/override.yml]
    project_directory: b/project
  - ${STACKS_TEST_DIR:-nope}/compose.yml
services:
  parent: { image: x }
"#,
        );
        write(dir, ".env", "# comment\nSTACKS_TEST_DIR=\"c\" # why\n");
        write(dir, "a/compose.yml", "services: { a: { image: x } }");
        // Includes of an included file are relative to its project directory.
        write(
            dir,
            "b/compose.yml",
            "include: [more.yml]\nservices: { b: { image: x } }",
        );
        write(dir, "b/override.yml", "services: { b: { image: y } }");
        write(
            dir,
            "b/project/more.yml",
            "services: { more: { image: x } }",
        );
        // Variables of the including file win over those of the included one.
        write(dir, "c/.env", "STACKS_TEST_DIR=d\nSTACKS_TEST_FILE=deep\n");
        write(
            dir,
            "c/compose.yml",
            "include: ['../${STACKS_TEST_DIR}/${STACKS_TEST_FILE}.yml']",
        );
        write(dir, "c/deep.yml", "services: { deep: { image: x } }");

        let tree = read_tree(&dir.join("compose.yml"));
        assert!(tree.errors.is_empty(), "{:?}", tree.errors);
        assert_eq!(names(&tree), ["parent", "a", "b", "more", "deep"]);
        assert_eq!(tree.services[2].image.as_deref(), Some("x"));
        assert_eq!(
            tree.services[4].compose_file.as_deref(),
            Some(dir.join("c/deep.yml").as_path())
        );
        assert_eq!(tree.files.len(), 7);
    }

    #[test]
    fn test_problems_are_reported() {
        let tmp = tempfile::TempDir::new().unwrap();
        let dir = tmp.path();
        write(
            dir,
            "compose.yml",
            "include: [a.yml, b.yml, missing.yml, 'oci://x/y', '${STACKS_TEST_UNSET}/c.yml']",
        );
        write(
            dir,
            "a.yml",
            "services: { db: { image: x } }\nnetworks: { proxy: { external: true } }",
        );
        write(
            dir,
            "b.yml",
            "include: [compose.yml]\nservices: { db: { image: y } }\nnetworks: { proxy: {} }",
        );

        let tree = read_tree(&dir.join("compose.yml"));
        assert_eq!(names(&tree), ["db"]);
        let errors: Vec<_> = tree.errors.iter().map(|(_, error)| error).collect();
        for (error, part) in errors.iter().zip([
            "service “db” is already defined in a.yml",
            "network “proxy” is external",
            "includes itself",
            "No such file",
            "not a local file",
            "STACKS_TEST_UNSET",
        ]) {
            assert!(error.contains(part), "“{part}” is missing in {errors:?}");
        }
        assert_eq!(errors.len(), 6);
    }
}
