use std::cell::Cell;
use std::path::Path;

use adw::prelude::*;
use gettextrs::gettext;
use gtk::glib;
use gtk::glib::Properties;
use gtk::glib::subclass::prelude::*;
use gtk::prelude::*;
use gtk::subclass::prelude::*;

use crate::compose::cli;
use crate::compose::cli::ComposeAction;
use crate::compose::models::StackLayout;
use crate::compose::parent;
use crate::rt;
use crate::utils;

mod imp {
    use super::*;

    #[derive(Debug, Default, Properties, gtk::CompositeTemplate)]
    #[properties(wrapper_type = super::StackDetailsPage)]
    #[template(string = r#"
    <interface>
      <template class="StacksStackDetailsPage" parent="AdwNavigationPage">
        <child>
          <object class="GtkBox">
            <property name="orientation">vertical</property>

            <!-- Header bar with action buttons -->
            <child>
              <object class="AdwHeaderBar">
                <child type="end">
                  <object class="GtkBox">
                    <property name="orientation">horizontal</property>
                    <property name="spacing">6</property>
                    <child>
                      <object class="GtkButton" id="create_parent_button">
                        <property name="icon-name">merge-symbolic</property>
                        <property name="tooltip-text">Create Parent File</property>
                        <property name="visible">false</property>
                      </object>
                    </child>
                    <child>
                      <object class="GtkButton" id="edit_button">
                        <property name="icon-name">document-edit-symbolic</property>
                        <property name="tooltip-text">Edit Stack</property>
                      </object>
                    </child>
                  </object>
                </child>
              </object>
            </child>

            <child>
              <object class="GtkScrolledWindow">
                <property name="hscrollbar-policy">never</property>
                <property name="vexpand">true</property>
                <child>
                  <object class="AdwClamp">
                    <property name="maximum-size">800</property>
                    <child>
                      <object class="GtkBox">
                        <property name="orientation">vertical</property>
                        <property name="spacing">24</property>
                        <property name="margin-top">24</property>
                        <property name="margin-bottom">24</property>
                        <property name="margin-start">12</property>
                        <property name="margin-end">12</property>

                        <!-- Stack info header -->
                        <child>
                          <object class="GtkBox">
                            <property name="orientation">vertical</property>
                            <property name="spacing">8</property>
                            <child>
                              <object class="GtkLabel" id="stack_name_label">
                                <property name="halign">start</property>
                                <property name="css-classes">title-1</property>
                              </object>
                            </child>
                            <child>
                              <object class="GtkLabel" id="stack_path_label">
                                <property name="halign">start</property>
                                <property name="css-classes">dim-label</property>
                                <property name="ellipsize">middle</property>
                              </object>
                            </child>
                          </object>
                        </child>

                        <!-- Stack actions row -->
                        <child>
                          <object class="GtkBox">
                            <property name="orientation">horizontal</property>
                            <property name="spacing">12</property>
                            <property name="halign">start</property>
                            <child>
                              <object class="GtkButton" id="compose_up_button">
                                <property name="css-classes">suggested-action&#10;pill</property>
                                <child>
                                  <object class="GtkBox">
                                    <property name="orientation">horizontal</property>
                                    <property name="spacing">6</property>
                                    <child>
                                      <object class="GtkImage">
                                        <property name="icon-name">media-playback-start-symbolic</property>
                                      </object>
                                    </child>
                                    <child>
                                      <object class="GtkLabel">
                                        <property name="label">Start</property>
                                      </object>
                                    </child>
                                  </object>
                                </child>
                              </object>
                            </child>
                            <child>
                              <object class="GtkButton" id="compose_down_button">
                                <property name="css-classes">destructive-action&#10;pill</property>
                                <child>
                                  <object class="GtkBox">
                                    <property name="orientation">horizontal</property>
                                    <property name="spacing">6</property>
                                    <child>
                                      <object class="GtkImage">
                                        <property name="icon-name">media-playback-stop-symbolic</property>
                                      </object>
                                    </child>
                                    <child>
                                      <object class="GtkLabel">
                                        <property name="label">Stop</property>
                                      </object>
                                    </child>
                                  </object>
                                </child>
                              </object>
                            </child>
                            <child>
                              <object class="GtkButton" id="compose_pull_button">
                                <property name="css-classes">pill</property>
                                <child>
                                  <object class="GtkBox">
                                    <property name="orientation">horizontal</property>
                                    <property name="spacing">6</property>
                                    <child>
                                      <object class="GtkImage">
                                        <property name="icon-name">folder-download-symbolic</property>
                                      </object>
                                    </child>
                                    <child>
                                      <object class="GtkLabel">
                                        <property name="label">Pull</property>
                                      </object>
                                    </child>
                                  </object>
                                </child>
                              </object>
                            </child>
                          </object>
                        </child>

                        <!-- Services group -->
                        <child>
                          <object class="AdwPreferencesGroup">
                            <property name="title">Services</property>
                            <child>
                              <object class="GtkListBox" id="services_list_box">
                                <property name="selection-mode">none</property>
                                <property name="css-classes">boxed-list</property>
                              </object>
                            </child>
                          </object>
                        </child>

                        <!-- Networks group -->
                        <child>
                          <object class="AdwPreferencesGroup" id="networks_group">
                            <property name="title">Networks</property>
                            <child>
                              <object class="GtkListBox" id="networks_list_box">
                                <property name="selection-mode">none</property>
                                <property name="css-classes">boxed-list</property>
                              </object>
                            </child>
                          </object>
                        </child>

                        <!-- Topology group -->
                        <child>
                          <object class="AdwPreferencesGroup" id="topology_group">
                            <property name="title">Topology</property>
                            <child>
                              <object class="StacksNetworkTopologyView" id="topology_view">
                                <property name="height-request">300</property>
                                <property name="css-classes">card</property>
                              </object>
                            </child>
                          </object>
                        </child>
                      </object>
                    </child>
                  </object>
                </child>
              </object>
            </child>
          </object>
        </child>
      </template>
    </interface>
    "#)]
    pub(crate) struct StackDetailsPage {
        #[template_child]
        pub(super) stack_name_label: gtk::TemplateChild<gtk::Label>,
        #[template_child]
        pub(super) stack_path_label: gtk::TemplateChild<gtk::Label>,
        #[template_child]
        pub(super) services_list_box: gtk::TemplateChild<gtk::ListBox>,
        #[template_child]
        pub(super) networks_group: gtk::TemplateChild<adw::PreferencesGroup>,
        #[template_child]
        pub(super) networks_list_box: gtk::TemplateChild<gtk::ListBox>,
        #[template_child]
        pub(super) topology_view: gtk::TemplateChild<crate::view::NetworkTopologyView>,
        #[template_child]
        pub(super) compose_up_button: gtk::TemplateChild<gtk::Button>,
        #[template_child]
        pub(super) compose_down_button: gtk::TemplateChild<gtk::Button>,
        #[template_child]
        pub(super) compose_pull_button: gtk::TemplateChild<gtk::Button>,
        #[template_child]
        pub(super) create_parent_button: gtk::TemplateChild<gtk::Button>,
        #[template_child]
        pub(super) edit_button: gtk::TemplateChild<gtk::Button>,
        /// Whether a compose command is running.
        pub(super) is_busy: Cell<bool>,
        #[property(get, set = Self::set_stack, nullable)]
        pub(super) stack: glib::WeakRef<crate::model::Stack>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for StackDetailsPage {
        const NAME: &'static str = "StacksStackDetailsPage";
        type Type = super::StackDetailsPage;
        type ParentType = adw::NavigationPage;

        fn class_init(klass: &mut Self::Class) {
            klass.bind_template();
        }

        fn instance_init(obj: &glib::subclass::InitializingObject<Self>) {
            obj.init_template();
        }
    }

    impl ObjectImpl for StackDetailsPage {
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

            // Wire up action buttons
            self.compose_up_button.connect_clicked(glib::clone!(
                #[weak(rename_to = page)]
                self,
                move |_| page.run(ComposeAction::Up {
                    detach: true,
                    build: false,
                })
            ));
            self.compose_down_button.connect_clicked(glib::clone!(
                #[weak(rename_to = page)]
                self,
                move |_| page.run(ComposeAction::Down {
                    remove_volumes: false,
                })
            ));
            self.compose_pull_button.connect_clicked(glib::clone!(
                #[weak(rename_to = page)]
                self,
                move |_| page.run(ComposeAction::Pull)
            ));

            self.create_parent_button.connect_clicked(glib::clone!(
                #[weak(rename_to = page)]
                self,
                move |_| {
                    glib::spawn_future_local(async move { page.create_parent_file().await });
                }
            ));

            self.edit_button.connect_clicked(glib::clone!(
                #[weak(rename_to = page)]
                self,
                move |_| {
                    if let Some(stack) = page.obj().stack() {
                        log::info!("Edit stack: {}", stack.name());
                        let nav_page = crate::view::StackEditorPage::new();
                        // Assume StackEditorPage has a way to bind the stack
                        nav_page.set_property("stack", &stack);
                        crate::utils::navigation_view(&*page.obj()).push(&nav_page);
                    }
                }
            ));
        }
    }

    impl WidgetImpl for StackDetailsPage {}
    impl adw::subclass::navigation_page::NavigationPageImpl for StackDetailsPage {}

    impl StackDetailsPage {
        /// Run a compose command for the whole stack and tell the user how it went.
        fn run(&self, action: ComposeAction) {
            let Some(stack) = self.obj().stack() else {
                return;
            };
            let Some(root_path) = stack.root_path() else {
                return;
            };
            // Without it, Docker Compose would use whichever engine is the default one.
            let Some(engine_url) = stack.engine_url() else {
                log::error!("Stack “{}” has no connection", stack.name());
                return;
            };
            let layout = stack.layout();
            let projects = stack.projects();
            let name = stack.name();
            let (success, failure) = match action {
                ComposeAction::Up { .. } => (
                    gettext!("Stack “{}” started", name),
                    gettext!("Error starting stack “{}”", name),
                ),
                ComposeAction::Down { .. } => (
                    gettext!("Stack “{}” stopped", name),
                    gettext!("Error stopping stack “{}”", name),
                ),
                _ => (
                    gettext!("Images of stack “{}” pulled", name),
                    gettext!("Error pulling images of stack “{}”", name),
                ),
            };

            // Outlives this page, which may be closed before the command has finished.
            let navigation_view = utils::navigation_view(&*self.obj());

            self.set_is_busy(true);
            let page = self.obj().downgrade();

            rt::Promise::new(async move {
                cli::run_stack_command(
                    &engine_url,
                    Path::new(&root_path),
                    &layout,
                    &projects,
                    action,
                )
                .await
            })
            .defer(glib::clone!(
                #[strong]
                page,
                #[weak]
                navigation_view,
                move |result| {
                    if let Some(page) = page.upgrade() {
                        page.imp().set_is_busy(false);
                    }

                    if let Err(ref e) = result {
                        log::error!("{failure}: {e}");
                    }
                    if navigation_view.root().is_none() {
                        return;
                    }
                    match result {
                        Ok(()) => utils::show_toast(&navigation_view, utils::escape(&success)),
                        Err(e) => utils::show_error_toast(
                            &navigation_view,
                            &utils::escape(&failure),
                            &utils::escape(&e.to_string()),
                        ),
                    }
                }
            ));
        }

        /// Let the service folders be imported by a compose file in the stack's own folder.
        async fn create_parent_file(&self) {
            let Some(stack) = self.obj().stack() else {
                return;
            };
            let Some(root_path) = stack.root_path() else {
                return;
            };

            let dialog = adw::AlertDialog::builder()
                .heading(gettext("Create Parent File?"))
                .body(gettext(
                    "A new compose.yml in the stack's folder will import the compose files of all \
                     service folders. The project name is added to each of those files, so that \
                     they share one Docker project.\n\nDocker names volumes after the project. If \
                     you ran a folder on its own before, its named volumes won't be found under \
                     the new name. Folders that are mounted as volumes aren't affected.",
                ))
                .build();
            dialog.add_responses(&[
                ("cancel", &gettext("_Cancel")),
                ("create", &gettext("_Create")),
            ]);
            dialog.set_default_response(Some("cancel"));
            dialog.set_response_appearance("create", adw::ResponseAppearance::Suggested);

            if "create" != dialog.choose_future(Some(&*self.obj())).await {
                return;
            }

            let result = parent::create_parent_file(Path::new(&root_path), &stack.projects());
            if let Err(ref e) = result {
                log::error!("Error creating parent file: {e:#}");
            }
            stack.reload();

            let Some(navigation_view) = utils::try_navigation_view(&*self.obj()) else {
                return;
            };
            match result {
                Ok(_) => utils::show_toast(&navigation_view, gettext("Parent file created")),
                Err(e) => utils::show_error_toast(
                    &navigation_view,
                    &gettext("Error creating parent file"),
                    &utils::escape(&format!("{e:#}")),
                ),
            }
        }

        fn update_create_parent_button(&self, stack: &crate::model::Stack) {
            self.create_parent_button.set_visible(
                stack.layout() == StackLayout::Nested
                    && stack.error().is_none()
                    && stack.service_count() > 0,
            );
        }

        fn set_is_busy(&self, is_busy: bool) {
            self.is_busy.set(is_busy);
            self.update_actions();
        }

        fn update_actions(&self) {
            // Docker Compose fails if there are no services.
            let has_services = self
                .obj()
                .stack()
                .is_some_and(|stack| stack.error().is_some() || stack.service_count() > 0);
            for button in [
                &self.compose_up_button,
                &self.compose_down_button,
                &self.compose_pull_button,
            ] {
                button.set_sensitive(has_services && !self.is_busy.get());
            }
            self.create_parent_button.set_sensitive(!self.is_busy.get());
        }

        fn set_stack(&self, value: Option<&crate::model::Stack>) {
            if self.obj().stack().as_ref() == value {
                return;
            }

            if let Some(stack) = value {
                // Bind name to title and label
                stack
                    .bind_property("name", &*self.obj(), "title")
                    .sync_create()
                    .build();
                stack
                    .bind_property("name", &*self.stack_name_label, "label")
                    .sync_create()
                    .build();

                self.update_create_parent_button(stack);
                stack.connect_layout_type_notify(glib::clone!(
                    #[weak(rename_to = page)]
                    self,
                    move |stack| {
                        page.update_create_parent_button(stack);
                        page.update_actions();
                    }
                ));

                // Show root path
                if let Some(path) = stack.root_path() {
                    self.stack_path_label.set_label(&path);
                }

                // Bind services list
                let service_list = stack.service_list();
                if true {
                    self.services_list_box
                        .bind_model(Some(&service_list), |item| {
                            let service =
                                item.downcast_ref::<crate::model::ComposeService>().unwrap();
                            glib::Object::builder::<crate::view::ComposeServiceSummaryRow>()
                                .property("service", service)
                                .build()
                                .upcast()
                        });
                }

                // Bind networks list
                let network_list = stack.network_list();
                if true {
                    self.networks_list_box
                        .bind_model(Some(&network_list), |item| {
                            let network =
                                item.downcast_ref::<crate::model::DockerNetwork>().unwrap();
                            glib::Object::builder::<crate::view::NetworkRow>()
                                .property("network", network)
                                .build()
                                .upcast()
                        });

                    // Show/hide networks group based on emptiness
                    let group = self.networks_group.get();
                    group.set_visible(network_list.len() > 0);
                    network_list.connect_items_changed(move |model, _, _, _| {
                        group.set_visible(model.n_items() > 0);
                    });
                }

                // Bind stack to topology view
                self.topology_view.set_property("stack", stack);
            }

            self.stack.set(value);
            self.update_actions();
        }
    }
}

glib::wrapper! {
    pub(crate) struct StackDetailsPage(ObjectSubclass<imp::StackDetailsPage>)
        @extends adw::NavigationPage, gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl StackDetailsPage {
    pub fn new() -> Self {
        glib::Object::new()
    }
}
