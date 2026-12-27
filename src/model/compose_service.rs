use gettextrs::gettext;
use gtk::glib;
use gtk::glib::Properties;
use gtk::glib::prelude::*;
use gtk::glib::subclass::prelude::*;
use gtk::subclass::prelude::*;

use crate::model;
use crate::view::container_status_css_class as status_css_class;

mod imp {
    use super::*;

    #[derive(Debug, Default, Properties)]
    #[properties(wrapper_type = super::ComposeService)]
    pub(crate) struct ComposeService {
        #[property(get, set)]
        pub(super) name: std::cell::RefCell<String>,
        #[property(get, set)]
        pub(super) image: std::cell::RefCell<String>,
        #[property(get, set, nullable)]
        pub(super) container_name: std::cell::RefCell<Option<String>>,
        #[property(get, set, nullable)]
        pub(super) restart_policy: std::cell::RefCell<Option<String>>,
        /// The service's own directory. Only set for the nested layout.
        #[property(get, set, nullable)]
        pub(super) folder_path: std::cell::RefCell<Option<String>>,
        #[property(get, set)]
        pub(super) ports_display: std::cell::RefCell<String>,
        #[property(get, set)]
        pub(super) volumes_display: std::cell::RefCell<String>,
        #[property(get, set)]
        pub(super) status_label: std::cell::RefCell<String>,
        #[property(get, set)]
        pub(super) status_css_class: std::cell::RefCell<String>,
        #[property(get, set)]
        pub(super) is_dirty: std::cell::Cell<bool>,
        #[property(get, set, nullable)]
        pub(super) live_container: std::cell::RefCell<Option<crate::model::Container>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for ComposeService {
        const NAME: &'static str = "ComposeService";
        type Type = super::ComposeService;
    }

    impl ObjectImpl for ComposeService {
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
    pub(crate) struct ComposeService(ObjectSubclass<imp::ComposeService>);
}

impl ComposeService {
    pub fn new(name: &str, image: &str) -> Self {
        glib::Object::builder()
            .property("name", name)
            .property("image", image)
            .build()
    }

    /// Create from a compose DTO model, formatting display properties.
    pub fn from_dto(dto: &crate::compose::models::ComposeService) -> Self {
        let image = dto.image.clone().unwrap_or_default();
        let obj = Self::new(&dto.name, &image);

        obj.set_container_name(dto.container_name.clone());
        obj.set_restart_policy(dto.restart.clone());
        obj.set_folder_path(
            dto.folder_path
                .as_ref()
                .map(|path| path.to_string_lossy().to_string()),
        );

        // Format ports for display
        if !dto.ports.is_empty() {
            obj.set_ports_display(
                dto.ports
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join(", "),
            );
        }

        // Format volumes for display
        if !dto.volumes.is_empty() {
            obj.set_volumes_display(
                dto.volumes
                    .iter()
                    .map(|v| {
                        // Shorten long paths
                        let v = v.to_string();
                        match v.char_indices().nth_back(36) {
                            Some((start, _)) if v.chars().count() > 40 => {
                                format!("...{}", &v[start..])
                            }
                            _ => v,
                        }
                    })
                    .collect::<Vec<_>>()
                    .join(", "),
            );
        }

        obj.update_live_status();

        obj
    }

    /// Link the service to its container, if there is one, and show that container's status.
    pub fn link_container(&self, container: Option<&model::Container>) {
        if self.live_container().as_ref() != container {
            self.set_live_container(container);
        }
        self.update_live_status();
    }

    fn update_live_status(&self) {
        let (label, css_class) = match self.live_container() {
            Some(container) => {
                let status = container.status();
                (status.to_string(), status_css_class(status))
            }
            None => (gettext("Not created"), "container-status-not-running"),
        };

        if self.status_label() != label {
            self.set_status_label(label);
        }
        if self.status_css_class() != css_class {
            self.set_status_css_class(css_class);
        }
    }
}
