use std::cell::RefCell;

use adw::prelude::*;
use adw::subclass::prelude::*;
use anyhow::Context;
use anyhow::Result;
use anyhow::ensure;
use gettextrs::gettext;
use gtk::glib;
use gtk::glib::Properties;

use crate::compose::deploy;
use crate::compose::models::DEFAULT_NETWORK;
use crate::compose::models::Network;
use crate::compose::models::StackLayout;
use crate::model;
use crate::utils;

mod imp {
    use super::*;

    #[derive(Debug, Default, Properties, gtk::CompositeTemplate)]
    #[properties(wrapper_type = super::StackNetworkPage)]
    #[template(string = r#"
    <interface>
      <template class="StacksStackNetworkPage" parent="AdwNavigationPage">
        <child>
          <object class="GtkBox">
            <property name="orientation">vertical</property>
            <child>
              <object class="AdwHeaderBar">
                <child type="end">
                  <object class="GtkButton" id="save_button">
                    <property name="label">Apply</property>
                    <property name="css-classes">suggested-action</property>
                  </object>
                </child>
              </object>
            </child>
            <child>
              <object class="AdwPreferencesPage">
                <child>
                  <object class="AdwPreferencesGroup" id="general_group">
                    <property name="title">General</property>
                    <property name="visible">false</property>
                    <child>
                      <object class="AdwEntryRow" id="name_entry">
                        <property name="title">Name</property>
                      </object>
                    </child>
                    <child>
                      <object class="AdwSwitchRow" id="external_row">
                        <property name="title">External</property>
                        <property name="subtitle">The network already exists outside of this stack</property>
                      </object>
                    </child>
                  </object>
                </child>
                <child>
                  <object class="AdwPreferencesGroup" id="services_group">
                    <property name="title">Services</property>
                    <property name="description">Services that share a network can reach each other by name. They stay in their other networks.</property>
                  </object>
                </child>
              </object>
            </child>
          </object>
        </child>
      </template>
    </interface>
    "#)]
    pub(crate) struct StackNetworkPage {
        #[template_child]
        pub(super) save_button: gtk::TemplateChild<gtk::Button>,
        #[template_child]
        pub(super) general_group: gtk::TemplateChild<adw::PreferencesGroup>,
        #[template_child]
        pub(super) name_entry: gtk::TemplateChild<adw::EntryRow>,
        #[template_child]
        pub(super) external_row: gtk::TemplateChild<adw::SwitchRow>,
        #[template_child]
        pub(super) services_group: gtk::TemplateChild<adw::PreferencesGroup>,
        #[property(get, set, construct_only)]
        pub(super) stack: glib::WeakRef<model::Stack>,
        /// The network in the plan of the stack. Not set for a new one.
        #[property(get, set, construct_only, nullable)]
        pub(super) network_name: RefCell<Option<String>>,
        /// The switches for the services, by name.
        pub(super) service_rows: RefCell<Vec<(String, adw::SwitchRow)>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for StackNetworkPage {
        const NAME: &'static str = "StacksStackNetworkPage";
        type Type = super::StackNetworkPage;
        type ParentType = adw::NavigationPage;

        fn class_init(klass: &mut Self::Class) {
            klass.bind_template();
        }

        fn instance_init(obj: &glib::subclass::InitializingObject<Self>) {
            obj.init_template();
        }
    }

    impl ObjectImpl for StackNetworkPage {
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

            self.save_button.connect_clicked(glib::clone!(
                #[weak(rename_to = page)]
                self,
                move |_| page.on_save()
            ));

            self.show_network();
        }
    }

    impl WidgetImpl for StackNetworkPage {}
    impl adw::subclass::navigation_page::NavigationPageImpl for StackNetworkPage {}

    impl StackNetworkPage {
        fn show_network(&self) {
            let name = self.obj().network_name();
            match &name {
                Some(name) => self.obj().set_title(name),
                None => {
                    self.obj().set_title(&gettext("Add Network"));
                    self.save_button.set_label(&gettext("Add"));
                    self.general_group.set_visible(true);
                }
            }

            let Some(stack) = self.obj().stack() else {
                return;
            };
            if stack.layout() == StackLayout::Nested {
                // Each folder would create a network of its own.
                self.external_row.set_active(true);
                self.external_row.set_sensitive(false);
                self.external_row.set_subtitle(&gettext(
                    "Without a parent file, only a network that already exists can connect the \
                     folders",
                ));
            }

            let services = stack
                .read_plan_state(|plan| {
                    let members = name
                        .as_ref()
                        .map(|name| plan.members(name))
                        .unwrap_or_default();
                    plan.working
                        .services
                        .iter()
                        .map(|(name, service)| {
                            (
                                name.clone(),
                                members.contains(&name.as_str()),
                                service.can_join_networks(),
                            )
                        })
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            self.services_group.set_visible(!services.is_empty());
            for (name, is_member, can_join) in services {
                let row = adw::SwitchRow::builder()
                    .use_markup(false)
                    .title(&name)
                    .active(is_member)
                    .sensitive(can_join)
                    .build();
                if !can_join {
                    row.set_subtitle(&gettext(
                        "The service has a “network_mode”, so it can’t join networks",
                    ));
                }
                self.services_group.add(&row);
                self.service_rows.borrow_mut().push((name, row));
            }
        }

        fn on_save(&self) {
            match self.apply() {
                Ok(()) => {
                    utils::navigation_view(&*self.obj()).pop();
                }
                Err(e) => utils::show_toast(&*self.obj(), utils::escape(&format!("{e:#}"))),
            }
        }

        /// Take over what was entered into the plan of the stack.
        fn apply(&self) -> Result<()> {
            let stack = self.obj().stack().context("The stack is gone")?;
            let rows = self.service_rows.borrow();

            let (name, network) = match self.obj().network_name() {
                Some(name) => (name, None),
                None => {
                    let name = self.name_entry.text().trim().to_owned();
                    ensure!(!name.is_empty(), "The network needs a name");
                    ensure!(
                        deploy::is_valid_name(&name),
                        "The name may only have letters, digits, “.”, “_” and “-”"
                    );
                    ensure!(
                        name != DEFAULT_NETWORK
                            && stack
                                .read_plan_state(|plan| !plan.working.networks.contains_key(&name))
                                == Some(true),
                        "The stack already has a network “{name}”"
                    );
                    ensure!(
                        stack.layout() != StackLayout::Nested
                            || rows.iter().any(|(_, row)| row.is_active()),
                        "Choose the services that use the network"
                    );
                    let network = if self.external_row.is_active() {
                        Network::external(&name)
                    } else {
                        Network::new(&name)
                    };
                    (name, Some(network))
                }
            };

            for (service, _) in rows.iter().filter(|(_, row)| !row.is_active()) {
                ensure!(
                    stack.read_plan_state(|plan| plan.is_route_network(service, &name))
                        != Some(true),
                    "Traefik reaches “{service}” through this network. Choose another one in the \
                     service first"
                );
            }

            stack.with_plan_state(|plan| {
                if let Some(network) = network {
                    plan.add_network(name.clone(), network);
                }
                for (service, row) in rows.iter() {
                    let is_member = plan.members(&name).contains(&service.as_str());
                    match row.is_active() {
                        true if !is_member => plan.connect(service, &name),
                        false if is_member => plan.disconnect(service, &name),
                        _ => {}
                    }
                }
            });
            Ok(())
        }
    }
}

glib::wrapper! {
    pub(crate) struct StackNetworkPage(ObjectSubclass<imp::StackNetworkPage>)
        @extends adw::NavigationPage, gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl StackNetworkPage {
    /// Edit a network in the plan of the stack, or add a new one if there is no name.
    pub fn new(stack: &model::Stack, network_name: Option<&str>) -> Self {
        glib::Object::builder()
            .property("stack", stack)
            .property("network-name", network_name)
            .build()
    }
}
