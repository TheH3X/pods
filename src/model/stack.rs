use std::cell::OnceCell;
use std::collections::HashMap;
use std::path::Path;
use std::path::PathBuf;

use anyhow::Context;
use anyhow::Result;
use gtk::gio::prelude::*;
use gtk::glib;
use gtk::glib::Properties;
use gtk::glib::subclass::prelude::*;

use crate::compose::deploy;
use crate::compose::deploy::DeployOptions;
use crate::compose::models::StackLayout;
use crate::compose::plan::PlanState;
use crate::model;

mod imp {
    use super::*;

    #[derive(Debug, Default, Properties)]
    #[properties(wrapper_type = super::Stack)]
    pub(crate) struct Stack {
        /// The client whose containers are linked to the services.
        #[property(get, set, nullable)]
        pub(super) client: glib::WeakRef<model::Client>,
        #[property(get, set)]
        pub(super) name: std::cell::RefCell<String>,
        #[property(get)]
        pub(super) service_list: OnceCell<crate::model::ComposeServiceList>,
        #[property(get)]
        pub(super) network_list: OnceCell<crate::model::DockerNetworkList>,
        #[property(get, set, nullable)]
        pub(super) root_path: std::cell::RefCell<Option<String>>,
        #[property(get, set, nullable)]
        pub(super) layout_type: std::cell::RefCell<Option<String>>,
        /// Why (part of) the stack could not be read.
        #[property(get, set, nullable)]
        pub(super) error: std::cell::RefCell<Option<String>>,
        #[property(get, set)]
        pub(super) service_count: std::cell::Cell<u32>,
        #[property(get, set)]
        pub(super) running_count: std::cell::Cell<u32>,
        #[property(get, set)]
        pub(super) stopped_count: std::cell::Cell<u32>,
        #[property(get, set)]
        pub(super) error_count: std::cell::Cell<u32>,
        #[property(get, set)]
        pub(super) is_dirty: std::cell::Cell<bool>,
        pub(super) plan_state: std::cell::RefCell<Option<PlanState>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Stack {
        const NAME: &'static str = "Stack";
        type Type = super::Stack;
    }

    impl ObjectImpl for Stack {
        fn properties() -> &'static [glib::ParamSpec] {
            Self::derived_properties()
        }

        fn set_property(&self, id: usize, value: &glib::Value, pspec: &glib::ParamSpec) {
            self.derived_set_property(id, value, pspec);
        }

        fn property(&self, id: usize, pspec: &glib::ParamSpec) -> glib::Value {
            self.derived_property(id, pspec)
        }
    }
}

glib::wrapper! {
    pub(crate) struct Stack(ObjectSubclass<imp::Stack>);
}

impl Stack {
    pub fn new(name: &str) -> Self {
        let obj: Self = glib::Object::builder().property("name", name).build();

        let service_list = crate::model::ComposeServiceList::new(&obj);
        obj.imp().service_list.set(service_list).unwrap();

        let network_list = crate::model::DockerNetworkList::new(&obj);
        obj.imp().network_list.set(network_list).unwrap();

        obj
    }

    /// Create a Stack from a compose discovery DTO.
    pub fn from_dto(dto: &crate::compose::models::Stack) -> Self {
        let obj = Self::new(&dto.name);
        obj.set_root_path(Some(dto.root_path.to_string_lossy().to_string()));
        obj.update_from_dto(dto, &[]);
        obj
    }

    fn update_from_dto(
        &self,
        dto: &crate::compose::models::Stack,
        containers: &[model::Container],
    ) {
        self.set_error(dto.error.clone());
        self.set_service_count(dto.services.len() as u32);
        self.service_list().update_from_dtos(dto.services.clone());
        self.network_list()
            .update_from_plan(&PlanState::from_stack(dto));
        self.link_containers(containers);
        // Last, because the views use its notification to update what depends on several properties.
        self.set_layout_type(Some(match dto.layout {
            StackLayout::Flat => "flat".to_string(),
            StackLayout::Modular => "modular".to_string(),
            StackLayout::Nested => "nested".to_string(),
        }));
    }

    /// Read the compose files again.
    pub fn reload(&self) -> Option<crate::compose::models::Stack> {
        let path = self.root_path()?;
        match crate::compose::discovery::scan_stack(Path::new(&path)) {
            Ok(dto) => {
                let containers: Vec<_> = self
                    .service_list()
                    .iter::<model::ComposeService>()
                    .filter_map(|service| service.unwrap().live_container())
                    .collect();
                self.update_from_dto(&dto, &containers);
                Some(dto)
            }
            Err(e) => {
                log::error!("Failed to scan stack {path}: {e}");
                None
            }
        }
    }

    /// Get aggregate status string for display.
    #[allow(dead_code)]
    pub fn status_summary(&self) -> String {
        let total = self.service_count();
        let running = self.running_count();
        let stopped = self.stopped_count();
        let errors = self.error_count();

        if errors > 0 {
            format!("{} error(s)", errors)
        } else if running == total {
            "Running".to_string()
        } else if running > 0 {
            format!("{} running, {} stopped", running, stopped)
        } else {
            "Stopped".to_string()
        }
    }

    /// Read the compose files again and start editing from there. Unsaved edits are lost.
    ///
    /// Files that failed to parse are missing from the scan, so there is no plan then.
    pub fn init_plan_state(&self) {
        let plan = self
            .reload()
            .filter(|dto| dto.error.is_none())
            .map(|dto| PlanState::from_stack(&dto));
        self.imp().plan_state.replace(plan);
        self.set_is_dirty(false);
    }

    /// Execute a closure with mutable access to the PlanState.
    /// Triggers is_dirty update.
    pub fn with_plan_state<F, R>(&self, f: F) -> Option<R>
    where
        F: FnOnce(&mut PlanState) -> R,
    {
        // The plan must not be borrowed anymore when `is-dirty` is notified.
        let (result, is_dirty) = {
            let mut plan = self.imp().plan_state.borrow_mut();
            let plan = plan.as_mut()?;
            (f(plan), plan.is_dirty())
        };
        self.set_is_dirty(is_dirty);
        Some(result)
    }

    /// The changes that `save` would make to the compose files, as a unified diff.
    pub fn preview(&self) -> Result<String> {
        self.with_files(deploy::preview)
    }

    /// Write the edits to the compose files.
    pub fn save(&self) -> Result<()> {
        self.with_files(|path, layout, plan| {
            deploy::write_to_disk(path, layout, plan, &DeployOptions::default())
        })?;
        self.init_plan_state();
        Ok(())
    }

    fn with_files<R>(
        &self,
        f: impl FnOnce(&Path, &StackLayout, &PlanState) -> Result<R>,
    ) -> Result<R> {
        let path = self.root_path().context("The stack has no folder")?;
        self.read_plan_state(|plan| f(Path::new(&path), &self.layout(), plan))
            .context("The stack can't be edited")?
    }

    /// Execute a closure with read-only access to the PlanState.
    pub fn read_plan_state<F, R>(&self, f: F) -> Option<R>
    where
        F: FnOnce(&PlanState) -> R,
    {
        self.imp().plan_state.borrow().as_ref().map(f)
    }

    /// The layout as its compose representation.
    pub fn layout(&self) -> StackLayout {
        match self.layout_type().as_deref() {
            Some("flat") => StackLayout::Flat,
            Some("modular") => StackLayout::Modular,
            _ => StackLayout::Nested,
        }
    }

    /// The URL of the engine that the stack runs on.
    pub fn engine_url(&self) -> Option<String> {
        self.client().map(|client| client.connection().url())
    }

    /// The compose projects of the existing containers, by the directory of their compose file.
    pub fn projects(&self) -> HashMap<PathBuf, String> {
        let Some(root) = self.root_path() else {
            return HashMap::new();
        };

        self.service_list()
            .iter::<model::ComposeService>()
            .map(Result::unwrap)
            .filter_map(|service| {
                let container = service.live_container()?;
                let dir = service.folder_path().unwrap_or_else(|| root.clone());
                (canonical(&container.compose_working_dir()?) == canonical(&dir))
                    .then_some((PathBuf::from(dir), container.stack_name()?))
            })
            .collect()
    }

    /// Link the services to their containers and update the status counts.
    pub fn link_containers(&self, containers: &[model::Container]) {
        let Some(root) = self.root_path() else { return };

        // Docker Compose labels containers with the resolved path.
        let root = canonical(&root);

        let (mut running, mut stopped, mut errors) = (0, 0, 0);

        for service in self
            .service_list()
            .iter::<model::ComposeService>()
            .map(Result::unwrap)
        {
            let dir = service
                .folder_path()
                .map_or_else(|| root.clone(), |path| canonical(&path));

            let container = containers
                .iter()
                .filter(|container| container.compose_service() == Some(service.name()))
                .filter_map(|container| {
                    let working_dir = canonical(&container.compose_working_dir()?);
                    // The service may also have been started from elsewhere in the stack.
                    working_dir
                        .starts_with(&root)
                        .then_some(((working_dir == dir, container.status()), container))
                })
                .max_by_key(|(rank, _)| *rank)
                .map(|(_, container)| container);

            service.link_container(container);

            match container.map(|container| container.status()) {
                Some(model::ContainerStatus::Running) => running += 1,
                Some(model::ContainerStatus::Dead | model::ContainerStatus::Restarting) => {
                    errors += 1
                }
                _ => stopped += 1,
            }
        }

        if (
            self.running_count(),
            self.stopped_count(),
            self.error_count(),
        ) != (running, stopped, errors)
        {
            self.set_running_count(running);
            self.set_stopped_count(stopped);
            self.set_error_count(errors);
        }
    }
}

fn canonical(path: &str) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| PathBuf::from(path))
}
