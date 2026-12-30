use std::cell::OnceCell;

use adw::prelude::*;
use adw::subclass::prelude::*;
use gettextrs::gettext;
use gtk::gio;
use gtk::glib;
use gtk::glib::Properties;

use crate::compose::models::DEFAULT_NETWORK;
use crate::compose::plan::ServiceEdit;
use crate::model;
use crate::utils;
use crate::view;

mod imp {
    use super::*;

    #[derive(Debug, Default, Properties, gtk::CompositeTemplate)]
    #[properties(wrapper_type = super::StackEditorPage)]
    #[template(string = r#"
    <interface>
      <template class="StacksStackEditorPage" parent="AdwNavigationPage">
        <child>
          <object class="GtkBox">
            <property name="orientation">vertical</property>
            <child>
              <object class="AdwHeaderBar">
                <child type="end">
                  <object class="GtkButton" id="save_button">
                    <property name="label">Save</property>
                    <property name="css-classes">suggested-action</property>
                    <property name="sensitive">false</property>
                  </object>
                </child>
                <child type="end">
                  <object class="GtkButton" id="review_plan_button">
                    <property name="label">Review Plan</property>
                    <property name="sensitive">false</property>
                  </object>
                </child>
                <child type="end">
                  <object class="GtkButton" id="discard_button">
                    <property name="icon-name">edit-undo-symbolic</property>
                    <property name="tooltip-text">Discard Changes</property>
                    <property name="sensitive">false</property>
                  </object>
                </child>
              </object>
            </child>
            <child>
              <object class="AdwBanner" id="error_banner">
                <property name="title">Some compose files have problems, so the stack can’t be edited</property>
              </object>
            </child>
            <child>
              <object class="AdwPreferencesPage">
                <child>
                  <object class="AdwPreferencesGroup">
                    <property name="title">Services</property>
                    <child>
                      <object class="GtkListBox" id="services_list_box">
                        <property name="selection-mode">none</property>
                        <property name="css-classes">boxed-list</property>
                      </object>
                    </child>
                    <child>
                      <object class="GtkButton" id="add_service_button">
                        <property name="label">Add Service</property>
                        <property name="margin-top">12</property>
                        <property name="sensitive">false</property>
                      </object>
                    </child>
                  </object>
                </child>
                <child>
                  <object class="AdwPreferencesGroup">
                    <property name="title">Networks</property>
                    <property name="description">Services that share a network can reach each other by name</property>
                    <child>
                      <object class="GtkListBox" id="networks_list_box">
                        <property name="selection-mode">none</property>
                        <property name="css-classes">boxed-list</property>
                      </object>
                    </child>
                    <child>
                      <object class="GtkButton" id="add_network_button">
                        <property name="label">Add Network</property>
                        <property name="margin-top">12</property>
                        <property name="sensitive">false</property>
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
    pub(crate) struct StackEditorPage {
        #[template_child]
        pub(super) services_list_box: gtk::TemplateChild<gtk::ListBox>,
        #[template_child]
        pub(super) add_service_button: gtk::TemplateChild<gtk::Button>,
        #[template_child]
        pub(super) networks_list_box: gtk::TemplateChild<gtk::ListBox>,
        #[template_child]
        pub(super) add_network_button: gtk::TemplateChild<gtk::Button>,
        #[template_child]
        pub(super) review_plan_button: gtk::TemplateChild<gtk::Button>,
        #[template_child]
        pub(super) save_button: gtk::TemplateChild<gtk::Button>,
        #[template_child]
        pub(super) discard_button: gtk::TemplateChild<gtk::Button>,
        #[template_child]
        pub(super) error_banner: gtk::TemplateChild<adw::Banner>,
        /// The services of the plan, which may differ from those on disk.
        pub(super) services: OnceCell<gio::ListStore>,
        pub(super) networks: OnceCell<gio::ListStore>,
        #[property(get, set = Self::set_stack, nullable)]
        pub(super) stack: glib::WeakRef<crate::model::Stack>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for StackEditorPage {
        const NAME: &'static str = "StacksStackEditorPage";
        type Type = super::StackEditorPage;
        type ParentType = adw::NavigationPage;

        fn class_init(klass: &mut Self::Class) {
            klass.bind_template();
        }

        fn instance_init(obj: &glib::subclass::InitializingObject<Self>) {
            obj.init_template();
        }
    }

    impl ObjectImpl for StackEditorPage {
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

            let services = self
                .services
                .get_or_init(gio::ListStore::new::<model::ComposeService>);
            self.services_list_box.bind_model(
                Some(services),
                glib::clone!(
                    #[weak(rename_to = page)]
                    self,
                    #[upgrade_or_panic]
                    move |item| {
                        let service = item.downcast_ref::<model::ComposeService>().unwrap();
                        let row = view::StackServiceRow::new();
                        row.set_service(Some(service));

                        let name = service.name();
                        row.remove_button().connect_clicked(glib::clone!(
                            #[weak]
                            page,
                            move |_| page.remove_service(&name)
                        ));
                        row.upcast()
                    }
                ),
            );
            services
                .bind_property("n-items", &*self.services_list_box, "visible")
                .transform_to(|_, len: u32| Some(len > 0))
                .sync_create()
                .build();

            self.services_list_box.connect_row_activated(glib::clone!(
                #[weak(rename_to = page)]
                self,
                move |_, row| {
                    if let Some(service) = row
                        .downcast_ref::<view::StackServiceRow>()
                        .and_then(view::StackServiceRow::service)
                    {
                        page.edit_service(Some(&service.name()));
                    }
                }
            ));
            self.add_service_button.connect_clicked(glib::clone!(
                #[weak(rename_to = page)]
                self,
                move |_| page.edit_service(None)
            ));

            let networks = self
                .networks
                .get_or_init(gio::ListStore::new::<model::DockerNetwork>);
            self.networks_list_box.bind_model(
                Some(networks),
                glib::clone!(
                    #[weak(rename_to = page)]
                    self,
                    #[upgrade_or_panic]
                    move |item| {
                        let network = item.downcast_ref::<model::DockerNetwork>().unwrap();
                        let row = view::NetworkRow::editable(network);

                        let name = network.name();
                        row.remove_button().connect_clicked(glib::clone!(
                            #[weak]
                            page,
                            move |_| page.remove_network(&name)
                        ));
                        row.upcast()
                    }
                ),
            );
            networks
                .bind_property("n-items", &*self.networks_list_box, "visible")
                .transform_to(|_, len: u32| Some(len > 0))
                .sync_create()
                .build();
            self.networks_list_box.connect_row_activated(glib::clone!(
                #[weak(rename_to = page)]
                self,
                move |_, row| {
                    if let Some(network) = row
                        .downcast_ref::<view::NetworkRow>()
                        .and_then(view::NetworkRow::network)
                    {
                        page.edit_network(Some(&network.name()));
                    }
                }
            ));
            self.add_network_button.connect_clicked(glib::clone!(
                #[weak(rename_to = page)]
                self,
                move |_| page.edit_network(None)
            ));

            self.discard_button.connect_clicked(glib::clone!(
                #[weak(rename_to = page)]
                self,
                move |_| {
                    glib::spawn_future_local(async move { page.discard().await });
                }
            ));
            self.review_plan_button.connect_clicked(glib::clone!(
                #[weak(rename_to = page)]
                self,
                move |_| page.review()
            ));
            self.save_button.connect_clicked(glib::clone!(
                #[weak(rename_to = page)]
                self,
                move |_| {
                    glib::spawn_future_local(async move { page.save().await });
                }
            ));
        }
    }

    impl WidgetImpl for StackEditorPage {}
    impl adw::subclass::navigation_page::NavigationPageImpl for StackEditorPage {}

    impl StackEditorPage {
        fn set_stack(&self, value: Option<&crate::model::Stack>) {
            if self.stack.upgrade().as_ref() == value {
                return;
            }

            self.stack.set(value.cloned().as_ref());

            if let Some(stack) = value {
                stack
                    .bind_property("name", &*self.obj(), "title")
                    .sync_create()
                    .build();

                // Edits that weren't saved are still there when the page is opened again.
                if !stack.is_dirty() {
                    stack.init_plan_state();
                }
                self.update(stack);
                stack.connect_is_dirty_notify(glib::clone!(
                    #[weak(rename_to = page)]
                    self,
                    move |stack| page.update(stack)
                ));
            }
        }

        fn update(&self, stack: &model::Stack) {
            let networks = stack.read_plan_state(|plan| {
                plan.working
                    .networks
                    .iter()
                    .map(|(name, dto)| model::DockerNetwork::from_dto(dto, &plan.members(name)))
                    .collect::<Vec<_>>()
            });
            let services = stack.read_plan_state(|plan| {
                plan.working
                    .services
                    .iter()
                    .map(|(name, dto)| {
                        let service = model::ComposeService::from_dto(dto);
                        service.set_is_dirty(plan.is_service_dirty(name));
                        service
                    })
                    .collect::<Vec<_>>()
            });

            self.error_banner.set_revealed(services.is_none());
            self.add_service_button.set_sensitive(services.is_some());
            self.add_network_button.set_sensitive(networks.is_some());
            for button in [
                &self.save_button,
                &self.review_plan_button,
                &self.discard_button,
            ] {
                button.set_sensitive(stack.is_dirty());
            }

            let store = self.services.get().unwrap();
            store.splice(0, store.n_items(), &services.unwrap_or_default());
            let store = self.networks.get().unwrap();
            store.splice(0, store.n_items(), &networks.unwrap_or_default());
        }

        fn edit_service(&self, name: Option<&str>) {
            if let Some(stack) = self.obj().stack() {
                utils::navigation_view(&*self.obj())
                    .push(&view::ComposeServiceEditorPage::new(&stack, name));
            }
        }

        fn edit_network(&self, name: Option<&str>) {
            if let Some(stack) = self.obj().stack() {
                utils::navigation_view(&*self.obj())
                    .push(&view::StackNetworkPage::new(&stack, name));
            }
        }

        fn remove_network(&self, name: &str) {
            let Some(stack) = self.obj().stack() else {
                return;
            };
            let members = stack
                .read_plan_state(|plan| {
                    // Services are in the default network whether it is configured or not.
                    match name {
                        DEFAULT_NETWORK => String::new(),
                        name => plan.members(name).join(", "),
                    }
                })
                .unwrap_or_default();
            if !members.is_empty() {
                utils::show_toast(
                    &*self.obj(),
                    utils::escape(&gettext!(
                        "“{}” can’t be removed, because it is used by: {}",
                        name,
                        members
                    )),
                );
                return;
            }
            stack.with_plan_state(|plan| plan.remove_network(name));
        }

        fn remove_service(&self, name: &str) {
            let Some(stack) = self.obj().stack() else {
                return;
            };
            let dependents = stack
                .read_plan_state(|plan| plan.dependents(name).join(", "))
                .unwrap_or_default();
            if !dependents.is_empty() {
                utils::show_toast(
                    &*self.obj(),
                    utils::escape(&gettext!(
                        "“{}” can’t be removed, because it is needed by: {}",
                        name,
                        dependents
                    )),
                );
                return;
            }
            stack.with_plan_state(|plan| plan.apply_edit(ServiceEdit::Remove(name.to_owned())));
        }

        async fn discard(&self) {
            let Some(stack) = self.obj().stack() else {
                return;
            };
            let dialog = adw::AlertDialog::builder()
                .heading(gettext("Discard Changes?"))
                .body(gettext(
                    "The services will be as they are in the compose files.",
                ))
                .build();
            dialog.add_responses(&[
                ("cancel", &gettext("_Cancel")),
                ("discard", &gettext("_Discard")),
            ]);
            dialog.set_default_response(Some("cancel"));
            dialog.set_response_appearance("discard", adw::ResponseAppearance::Destructive);

            if "discard" == dialog.choose_future(Some(&*self.obj())).await {
                stack.init_plan_state();
            }
        }

        fn review(&self) {
            let Some(stack) = self.obj().stack() else {
                return;
            };
            match stack.preview() {
                Ok(diff) => {
                    let review_page = view::PlanReviewPage::new();
                    review_page.set_title(&gettext("Review Plan"));
                    review_page.set_diff(Some(diff));
                    review_page.save_button().connect_clicked(glib::clone!(
                        #[weak(rename_to = page)]
                        self,
                        move |_| {
                            glib::spawn_future_local(async move { page.save().await });
                        }
                    ));
                    utils::navigation_view(&*self.obj()).push(&review_page);
                }
                Err(e) => self.show_error(&e),
            }
        }

        /// Write the changes to the compose files and go back to where the editor was opened.
        async fn save(&self) {
            let Some(stack) = self.obj().stack() else {
                return;
            };
            // This page isn't the visible one if the changes are saved from the review.
            let navigation_view = utils::navigation_view(&*self.obj());

            let removed = stack
                .read_plan_state(|plan| plan.change_summary().removed)
                .unwrap_or_default();
            if !removed.is_empty() {
                let dialog = adw::AlertDialog::builder()
                    .heading(gettext("Remove Services?"))
                    .body(gettext!(
                        "These services will be removed from the stack: {}\n\nTheir data folders \
                         stay, and the compose files are backed up. Containers that still run \
                         aren’t stopped.",
                        removed.join(", ")
                    ))
                    .build();
                dialog.add_responses(&[
                    ("cancel", &gettext("_Cancel")),
                    ("save", &gettext("_Remove and Save")),
                ]);
                dialog.set_default_response(Some("cancel"));
                dialog.set_response_appearance("save", adw::ResponseAppearance::Destructive);

                if "save" != dialog.choose_future(Some(&navigation_view)).await {
                    return;
                }
            }

            // Docker Compose would leave them running, and they block the ports of the new ones.
            let replaced = self.renamed_containers(&stack);
            if !replaced.is_empty() {
                let names: Vec<_> = replaced.iter().map(model::Container::name).collect();
                let dialog = adw::AlertDialog::builder()
                    .heading(gettext("Replace Containers?"))
                    .body(gettext!(
                        "Renamed services get new containers when the stack is started. These \
                         containers with the old names will be removed: {}\n\nData in named volumes \
                         and folders stays.",
                        names.join(", ")
                    ))
                    .build();
                dialog.add_responses(&[
                    ("cancel", &gettext("_Cancel")),
                    ("save", &gettext("_Remove and Save")),
                ]);
                dialog.set_default_response(Some("cancel"));
                dialog.set_response_appearance("save", adw::ResponseAppearance::Destructive);

                if "save" != dialog.choose_future(Some(&navigation_view)).await {
                    return;
                }
            }

            match stack.save() {
                Ok(()) => {
                    for container in replaced {
                        let name = container.name();
                        container.remove(glib::clone!(
                            #[weak]
                            navigation_view,
                            move |result| {
                                if let Err(e) = result {
                                    log::error!("Error removing container {name}: {e:#}");
                                    if navigation_view.root().is_some() {
                                        utils::show_error_toast(
                                            &navigation_view,
                                            &utils::escape(&gettext!(
                                                "Error removing container “{}”",
                                                name
                                            )),
                                            &utils::escape(&e.to_string()),
                                        );
                                    }
                                }
                            }
                        ));
                    }
                    utils::show_toast(
                        &navigation_view,
                        utils::escape(&gettext!(
                            "Stack “{}” saved. Start it to apply the changes.",
                            stack.name()
                        )),
                    );
                    if let Some(previous_page) = navigation_view.previous_page(&*self.obj()) {
                        navigation_view.pop_to_page(&previous_page);
                    }
                }
                Err(e) => self.show_error(&e),
            }
        }

        /// The containers that renamed services have under their old names.
        fn renamed_containers(&self, stack: &model::Stack) -> Vec<model::Container> {
            let renamed = stack
                .read_plan_state(|plan| plan.change_summary().renamed)
                .unwrap_or_default();
            stack
                .service_list()
                .iter::<model::ComposeService>()
                .map(Result::unwrap)
                .filter(|service| renamed.iter().any(|(old, _)| *old == service.name()))
                .filter_map(|service| service.live_container())
                .collect()
        }

        fn show_error(&self, e: &anyhow::Error) {
            log::error!("Error saving stack: {e:#}");
            // The reason and the file don't fit into a toast.
            let dialog = adw::AlertDialog::builder()
                .heading(gettext("Error Saving Stack"))
                .body(format!("{e:#}"))
                .build();
            dialog.add_response("close", &gettext("_Close"));
            dialog.present(Some(&utils::navigation_view(&*self.obj())));
        }
    }
}

glib::wrapper! {
    pub(crate) struct StackEditorPage(ObjectSubclass<imp::StackEditorPage>)
        @extends adw::NavigationPage, gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl StackEditorPage {
    pub fn new() -> Self {
        glib::Object::new()
    }
}
