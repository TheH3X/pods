use std::path::Path;
use std::path::PathBuf;

use anyhow::Context;
use anyhow::Result;
use gtk::glib;
use gtk::glib::Properties;
use gtk::glib::prelude::*;
use gtk::glib::subclass::prelude::*;
use gtk::prelude::*;
use gtk::subclass::prelude::*;
use std::cell::OnceCell;

use crate::compose::parent;
use crate::model;
use crate::model::StackList;
use crate::utils;

const SETTINGS_KEY: &str = "stacks-folder";

mod imp {
    use super::*;

    #[derive(Debug, Default, Properties)]
    #[properties(wrapper_type = super::StackManager)]
    pub(crate) struct StackManager {
        #[property(get, set, construct_only)]
        pub(super) stack_list: OnceCell<StackList>,
        #[property(get, set, nullable)]
        pub(super) root_path: std::cell::RefCell<Option<String>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for StackManager {
        const NAME: &'static str = "StackManager";
        type Type = super::StackManager;
    }

    impl ObjectImpl for StackManager {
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
    pub(crate) struct StackManager(ObjectSubclass<imp::StackManager>);
}

impl StackManager {
    pub fn new(stack_list: &StackList) -> Self {
        let obj: Self = glib::Object::builder()
            .property("stack-list", stack_list)
            .build();

        // Other stacks shouldn't show up in place of those in a folder that is missing.
        let path = Self::remembered_root().unwrap_or_else(Self::default_root);
        if path.is_dir() {
            obj.set_root_path(Some(path.to_string_lossy().to_string()));
            obj.refresh();
        }

        obj
    }

    /// The directory that the user opened the last time.
    pub fn remembered_root() -> Option<PathBuf> {
        let path = utils::PodsSettings::default().string(SETTINGS_KEY);
        (!path.is_empty()).then(|| PathBuf::from(path))
    }

    /// The directory that is opened at the start if there is no remembered one.
    pub fn default_root() -> PathBuf {
        glib::home_dir().join("opt").join("docker-stacks")
    }

    /// Create a stack without services in the root directory, which is changed to the given one.
    pub fn create_stack(&self, root_path: &str, name: &str) -> Result<model::Stack> {
        parent::create_stack(Path::new(root_path), name)?;
        self.set_root_and_refresh(root_path);
        self.stack_list()
            .find_stack(name)
            .context("The new stack can't be read")
    }

    /// Rescan the root directory and update the stack list.
    pub fn refresh(&self) {
        if let Some(path_str) = self.root_path() {
            let path = PathBuf::from(path_str);
            match crate::compose::discovery::scan_root(&path) {
                Ok(stacks) => {
                    log::info!("Discovered {} stacks in {}", stacks.len(), path.display());
                    self.stack_list().update_from_scan(stacks);
                }
                Err(e) => {
                    log::error!("Failed to scan stacks directory: {}", e);
                }
            }
        }
    }

    /// Set a new root path, also for the next start, and trigger a refresh.
    pub fn set_root_and_refresh(&self, path: &str) {
        if let Err(e) = utils::PodsSettings::default().set_string(SETTINGS_KEY, path) {
            log::error!("Failed to remember the stacks folder: {e}");
        }
        self.set_root_path(Some(path.to_string()));
        self.refresh();
    }

    /// Check if a root path is set and valid.
    pub fn has_valid_root(&self) -> bool {
        self.root_path()
            .map(|p| PathBuf::from(p).exists())
            .unwrap_or(false)
    }
}
