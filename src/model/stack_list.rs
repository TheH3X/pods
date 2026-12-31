use gtk::gio;
use gtk::glib;
use gtk::glib::Properties;
use gtk::glib::subclass::prelude::*;
use gtk::prelude::*;
use gtk::subclass::prelude::*;

use crate::model::Client;

mod imp {
    use super::*;

    #[derive(Debug, Properties)]
    #[properties(wrapper_type = super::StackList)]
    pub(crate) struct StackList {
        #[property(get, set, construct_only, nullable)]
        pub(super) client: glib::WeakRef<Client>,
        // The list model
        pub(super) store: gio::ListStore,
    }

    impl Default for StackList {
        fn default() -> Self {
            Self {
                client: glib::WeakRef::new(),
                store: gio::ListStore::new::<crate::model::Stack>(),
            }
        }
    }

    #[glib::object_subclass]
    impl ObjectSubclass for StackList {
        const NAME: &'static str = "StackList";
        type Type = super::StackList;
        type Interfaces = (gio::ListModel,);
    }

    impl ObjectImpl for StackList {
        fn properties() -> &'static [glib::ParamSpec] {
            Self::derived_properties()
        }

        fn set_property(&self, id: usize, value: &glib::Value, pspec: &glib::ParamSpec) {
            self.derived_set_property(id, value, pspec);
        }

        fn property(&self, id: usize, pspec: &glib::ParamSpec) -> glib::Value {
            self.derived_property(id, pspec)
        }

        fn constructed(&self) {
            self.parent_constructed();
        }
    }

    impl ListModelImpl for StackList {
        fn item_type(&self) -> glib::Type {
            crate::model::Stack::static_type()
        }

        fn n_items(&self) -> u32 {
            self.store.n_items()
        }

        fn item(&self, position: u32) -> Option<glib::Object> {
            self.store.item(position)
        }
    }
}

glib::wrapper! {
    pub(crate) struct StackList(ObjectSubclass<imp::StackList>)
        @implements gio::ListModel;
}

impl StackList {
    pub fn new(client: &Client) -> Self {
        glib::Object::builder().property("client", client).build()
    }

    /// Replace all stacks from a scan result. Those with unsaved edits are kept.
    pub fn update_from_scan(&self, stacks: Vec<crate::compose::models::Stack>) {
        let store = &self.imp().store;
        let old_len = store.n_items();
        let edited: Vec<_> = store
            .iter::<crate::model::Stack>()
            .map(Result::unwrap)
            .filter(|stack| stack.is_dirty())
            .collect();
        store.remove_all();

        for dto in &stacks {
            let path = dto.root_path.to_string_lossy();
            match edited
                .iter()
                .find(|stack| stack.root_path().as_deref() == Some(&*path))
            {
                Some(stack) => {
                    stack.reload();
                    store.append(stack);
                }
                None => {
                    let stack = crate::model::Stack::from_dto(dto);
                    stack.set_client(self.client());
                    store.append(&stack);
                }
            }
        }

        // Notify the ListModel about the change
        self.items_changed(0, old_len, store.n_items());
    }

    /// Find a stack by name.
    #[allow(dead_code)]
    pub fn find_stack(&self, name: &str) -> Option<crate::model::Stack> {
        let store = &self.imp().store;
        for i in 0..store.n_items() {
            if let Some(obj) = store.item(i)
                && let Ok(stack) = obj.downcast::<crate::model::Stack>()
                && stack.name() == name
            {
                return Some(stack);
            }
        }
        None
    }

    /// Find a specific service across all stacks by project and service name.
    #[allow(dead_code)]
    pub fn find_service(
        &self,
        project: &str,
        service: &str,
    ) -> Option<crate::model::ComposeService> {
        if let Some(stack) = self.find_stack(project) {
            return stack.service_list().find_service(service);
        }
        None
    }

    /// Get the number of stacks.
    #[allow(dead_code)]
    pub fn len(&self) -> u32 {
        self.imp().store.n_items()
    }

    /// Check if the list is empty.
    #[allow(dead_code)]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}
