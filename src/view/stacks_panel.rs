use adw::subclass::prelude::*;
use gtk::gio;
use gtk::glib;
use gtk::glib::Properties;
use gtk::glib::prelude::*;
use gtk::prelude::*;

use crate::model::StackList;

mod imp {
    use super::*;

    #[derive(Debug, Default, Properties, gtk::CompositeTemplate)]
    #[properties(wrapper_type = super::StacksPanel)]
    #[template(string = r#"
    <interface>
      <template class="StacksStacksPanel" parent="GtkBox">
        <property name="orientation">vertical</property>

        <!-- Empty state / Open folder prompt -->
        <child>
          <object class="AdwStatusPage" id="empty_page">
            <property name="icon-name">view-grid-symbolic</property>
            <property name="title">No Stacks Found</property>
            <property name="description">Open a docker-stacks directory or create a stack to get started</property>
            <property name="vexpand">true</property>
            <child>
              <object class="GtkBox">
                <property name="orientation">vertical</property>
                <property name="spacing">12</property>
                <property name="halign">center</property>
                <child>
                  <object class="GtkButton" id="open_folder_button">
                    <property name="label">Open Folder…</property>
                    <property name="css-classes">suggested-action&#10;pill</property>
                  </object>
                </child>
                <child>
                  <object class="GtkButton" id="new_stack_button">
                    <property name="label">New Stack</property>
                    <property name="css-classes">pill</property>
                  </object>
                </child>
              </object>
            </child>
          </object>
        </child>

        <!-- Stack list view -->
        <child>
          <object class="GtkBox" id="list_container">
            <property name="orientation">vertical</property>
            <property name="visible">false</property>
            <child>
              <object class="GtkBox">
                <property name="orientation">horizontal</property>
                <property name="spacing">6</property>
                <property name="margin-start">12</property>
                <property name="margin-end">12</property>
                <property name="margin-top">6</property>
                <property name="margin-bottom">6</property>
                <child>
                  <object class="GtkSearchEntry" id="search_entry">
                    <property name="hexpand">true</property>
                    <property name="placeholder-text">Search stacks…</property>
                  </object>
                </child>
                <child>
                  <object class="GtkButton" id="add_stack_button">
                    <property name="icon-name">list-add-symbolic</property>
                    <property name="tooltip-text">New Stack</property>
                  </object>
                </child>
                <child>
                  <object class="GtkButton" id="refresh_button">
                    <property name="icon-name">view-refresh-symbolic</property>
                    <property name="tooltip-text">Refresh</property>
                  </object>
                </child>
              </object>
            </child>
            <child>
              <object class="GtkScrolledWindow">
                <property name="hscrollbar-policy">never</property>
                <property name="vexpand">true</property>
                <child>
                  <object class="GtkListBox" id="list_box">
                    <property name="selection-mode">none</property>
                    <property name="css-classes">boxed-list</property>
                    <property name="margin-start">12</property>
                    <property name="margin-end">12</property>
                    <property name="margin-top">6</property>
                    <property name="margin-bottom">12</property>
                  </object>
                </child>
              </object>
            </child>
          </object>
        </child>
      </template>
    </interface>
    "#)]
    pub(crate) struct StacksPanel {
        #[template_child]
        pub(super) list_box: gtk::TemplateChild<gtk::ListBox>,
        #[template_child]
        pub(super) empty_page: gtk::TemplateChild<adw::StatusPage>,
        #[template_child]
        pub(super) list_container: gtk::TemplateChild<gtk::Box>,
        #[template_child]
        pub(super) search_entry: gtk::TemplateChild<gtk::SearchEntry>,
        #[template_child]
        pub(super) open_folder_button: gtk::TemplateChild<gtk::Button>,
        #[template_child]
        pub(super) new_stack_button: gtk::TemplateChild<gtk::Button>,
        /// The same as `new_stack_button`, for when there are stacks already.
        #[template_child]
        pub(super) add_stack_button: gtk::TemplateChild<gtk::Button>,
        #[template_child]
        pub(super) refresh_button: gtk::TemplateChild<gtk::Button>,
        /// Bound from client.stack_manager — used for folder selection & refresh.
        #[property(get, set, nullable)]
        pub(super) stack_manager: glib::WeakRef<crate::model::StackManager>,
        /// Derived from stack_manager.stack_list — used for list binding.
        #[property(get, set = Self::set_stack_list, nullable)]
        pub(super) stack_list: glib::WeakRef<StackList>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for StacksPanel {
        const NAME: &'static str = "StacksStacksPanel";
        type Type = super::StacksPanel;
        type ParentType = gtk::Box;

        fn class_init(klass: &mut Self::Class) {
            klass.bind_template();
        }

        fn instance_init(obj: &glib::subclass::InitializingObject<Self>) {
            obj.init_template();
        }
    }

    impl ObjectImpl for StacksPanel {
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

            let obj = self.obj().clone();

            // ── Open folder button ──────────────────────────────────────────
            self.open_folder_button.connect_clicked(glib::clone!(
                #[weak]
                obj,
                move |_| {
                    let dialog = gtk::FileDialog::builder()
                        .title("Select docker-stacks root directory")
                        .modal(true)
                        .build();

                    dialog.select_folder(
                        obj.root()
                            .and_then(|r| r.downcast::<gtk::Window>().ok())
                            .as_ref(),
                        gio::Cancellable::NONE,
                        glib::clone!(
                            #[weak]
                            obj,
                            move |result| {
                                if let Ok(folder) = result {
                                    if let Some(path) = folder.path() {
                                        let path_str = path.to_string_lossy().to_string();
                                        log::info!("Selected stacks root: {}", path_str);
                                        if let Some(mgr) = obj.stack_manager() {
                                            mgr.set_root_and_refresh(&path_str);
                                        }
                                    }
                                }
                            }
                        ),
                    );
                }
            ));

            // ── New stack buttons ───────────────────────────────────────────
            for button in [&self.new_stack_button, &self.add_stack_button] {
                button.connect_clicked(glib::clone!(
                    #[weak]
                    obj,
                    move |_| {
                        if let Some(mgr) = obj.stack_manager() {
                            let nav_page = crate::view::StackCreationPage::new(&mgr);
                            crate::utils::navigation_view(&obj).push(&nav_page);
                        }
                    }
                ));
            }

            // ── Refresh button ──────────────────────────────────────────────
            self.refresh_button.connect_clicked(glib::clone!(
                #[weak]
                obj,
                move |_| {
                    log::info!("Refreshing stacks");
                    if let Some(mgr) = obj.stack_manager() {
                        mgr.refresh();
                    }
                }
            ));

            // ── Row activation → navigate to StackDetailsPage ───────────────
            self.list_box.connect_row_activated(glib::clone!(
                #[weak]
                obj,
                move |_, row| {
                    let stack_row = row.downcast_ref::<crate::view::StackRow>().unwrap();
                    if let Some(stack) = stack_row.stack() {
                        let details = crate::view::StackDetailsPage::new();
                        details.set_stack(Some(&stack));
                        crate::utils::navigation_view(&obj).push(&details);
                    }
                }
            ));
        }
    }

    impl WidgetImpl for StacksPanel {}
    impl BoxImpl for StacksPanel {}

    impl StacksPanel {
        fn set_stack_list(&self, value: Option<&StackList>) {
            if self.stack_list.upgrade().as_ref() == value {
                return;
            }

            self.stack_list.set(value);

            if let Some(list) = value {
                let has_items = list.n_items() > 0;
                self.empty_page.set_visible(!has_items);
                self.list_container.set_visible(has_items);

                self.list_box.bind_model(Some(list), |item| {
                    let stack = item.downcast_ref::<crate::model::Stack>().unwrap();
                    glib::Object::builder::<crate::view::StackRow>()
                        .property("stack", stack)
                        .build()
                        .upcast()
                });

                // Update visibility when items change
                let empty_page = self.empty_page.clone();
                let list_container = self.list_container.clone();
                list.connect_items_changed(move |model, _, _, _| {
                    let has_items = model.n_items() > 0;
                    empty_page.set_visible(!has_items);
                    list_container.set_visible(has_items);
                });
            } else {
                // No list — show empty state
                self.empty_page.set_visible(true);
                self.list_container.set_visible(false);
            }
        }
    }
}

glib::wrapper! {
    pub(crate) struct StacksPanel(ObjectSubclass<imp::StacksPanel>)
        @extends gtk::Box, gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl StacksPanel {
    pub fn new() -> Self {
        glib::Object::new()
    }
}
