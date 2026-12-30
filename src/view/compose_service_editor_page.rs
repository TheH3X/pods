use std::cell::OnceCell;
use std::cell::RefCell;

use adw::prelude::*;
use adw::subclass::prelude::*;
use anyhow::Context;
use anyhow::Result;
use anyhow::ensure;
use gettextrs::gettext;
use gtk::gio;
use gtk::glib;
use gtk::glib::Properties;

use crate::compose::form::ServiceForm;
use crate::compose::models::ComposeService;
use crate::compose::models::DEFAULT_NETWORK;
use crate::compose::models::StackLayout;
use crate::compose::plan::PlanState;
use crate::compose::plan::ServiceEdit;
use crate::compose::syntax::Entry;
use crate::compose::syntax::Names;
use crate::compose::traefik::Route;
use crate::compose::traefik::Routing;
use crate::model;
use crate::utils;
use crate::view;

const RESTART_POLICIES: &[&str] = &["no", "always", "unless-stopped", "on-failure"];

mod imp {
    use super::*;

    #[derive(Debug, Default, Properties, gtk::CompositeTemplate)]
    #[properties(wrapper_type = super::ComposeServiceEditorPage)]
    #[template(string = r#"
    <interface>
      <template class="StacksComposeServiceEditorPage" parent="AdwNavigationPage">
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
              <object class="GtkScrolledWindow">
                <property name="hscrollbar-policy">never</property>
                <property name="vexpand">true</property>
                <child>
                  <object class="AdwClamp">
                    <property name="maximum-size">800</property>
                    <child>
                      <object class="AdwPreferencesPage">

                        <!-- General section -->
                        <child>
                          <object class="AdwPreferencesGroup">
                            <property name="title">General</property>
                            <child>
                              <object class="AdwEntryRow" id="name_entry">
                                <property name="title">Name</property>
                              </object>
                            </child>
                            <child>
                              <object class="AdwEntryRow" id="image_entry">
                                <property name="title">Image</property>
                              </object>
                            </child>
                            <child>
                              <object class="AdwEntryRow" id="container_name_entry">
                                <property name="title">Container Name</property>
                              </object>
                            </child>
                            <child>
                              <object class="AdwComboRow" id="restart_combo">
                                <property name="title">Restart Policy</property>
                              </object>
                            </child>
                          </object>
                        </child>

                        <!-- Ports section -->
                        <child>
                          <object class="AdwPreferencesGroup">
                            <property name="title">Ports</property>
                            <property name="description">Map host ports to container ports</property>
                            <child>
                              <object class="GtkListBox" id="ports_list_box">
                                <property name="selection-mode">none</property>
                                <property name="css-classes">boxed-list</property>
                              </object>
                            </child>
                            <child>
                              <object class="GtkButton" id="add_port_button">
                                <property name="label">Add Port Mapping</property>
                                <property name="margin-top">8</property>
                                <property name="halign">start</property>
                                <property name="css-classes">flat</property>
                              </object>
                            </child>
                          </object>
                        </child>

                        <!-- Volumes section -->
                        <child>
                          <object class="AdwPreferencesGroup">
                            <property name="title">Volumes</property>
                            <property name="description">Bind mounts and named volumes</property>
                            <child>
                              <object class="GtkListBox" id="volumes_list_box">
                                <property name="selection-mode">none</property>
                                <property name="css-classes">boxed-list</property>
                              </object>
                            </child>
                            <child>
                              <object class="GtkButton" id="add_volume_button">
                                <property name="label">Add Volume</property>
                                <property name="margin-top">8</property>
                                <property name="halign">start</property>
                                <property name="css-classes">flat</property>
                              </object>
                            </child>
                          </object>
                        </child>

                        <!-- Environment section -->
                        <child>
                          <object class="AdwPreferencesGroup">
                            <property name="title">Environment</property>
                            <property name="description">Container environment variables</property>
                            <child>
                              <object class="GtkListBox" id="env_list_box">
                                <property name="selection-mode">none</property>
                                <property name="css-classes">boxed-list</property>
                              </object>
                            </child>
                            <child>
                              <object class="GtkButton" id="add_env_button">
                                <property name="label">Add Variable</property>
                                <property name="margin-top">8</property>
                                <property name="halign">start</property>
                                <property name="css-classes">flat</property>
                              </object>
                            </child>
                          </object>
                        </child>

                        <!-- Networks section -->
                        <child>
                          <object class="AdwPreferencesGroup" id="networks_group">
                            <property name="title">Networks</property>
                            <property name="description">Services that share a network can reach each other by name</property>
                          </object>
                        </child>

                        <!-- Dependencies section -->
                        <child>
                          <object class="AdwPreferencesGroup" id="dependencies_group">
                            <property name="title">Dependencies</property>
                            <property name="description">Services that are started before this one</property>
                          </object>
                        </child>

                        <!-- Traefik section -->
                        <child>
                          <object class="AdwPreferencesGroup">
                            <property name="title">Traefik</property>
                            <child>
                              <object class="AdwExpanderRow" id="route_row">
                                <property name="title">Publish with Traefik</property>
                                <property name="subtitle">Adds the labels for a host name</property>
                                <property name="show-enable-switch">true</property>
                                <property name="enable-expansion">false</property>
                                <child>
                                  <object class="AdwEntryRow" id="route_host_entry">
                                    <property name="title">Host Name</property>
                                  </object>
                                </child>
                                <child>
                                  <object class="AdwEntryRow" id="route_port_entry">
                                    <property name="title">Container Port</property>
                                  </object>
                                </child>
                                <child>
                                  <object class="AdwComboRow" id="route_network_combo">
                                    <property name="title">Network</property>
                                    <property name="subtitle">Traefik must be in it, too</property>
                                  </object>
                                </child>
                                <child>
                                  <object class="AdwEntryRow" id="route_entry_points_entry">
                                    <property name="title">Entry Points</property>
                                  </object>
                                </child>
                                <child>
                                  <object class="AdwSwitchRow" id="route_tls_row">
                                    <property name="title">HTTPS</property>
                                  </object>
                                </child>
                                <child>
                                  <object class="AdwEntryRow" id="route_cert_resolver_entry">
                                    <property name="title">Certificate Resolver</property>
                                    <property name="visible" bind-source="route_tls_row" bind-property="active" bind-flags="sync-create"/>
                                  </object>
                                </child>
                              </object>
                            </child>
                          </object>
                        </child>

                        <!-- Labels section -->
                        <child>
                          <object class="AdwPreferencesGroup">
                            <property name="title">Labels</property>
                            <property name="description">Other container labels</property>
                            <child>
                              <object class="GtkListBox" id="labels_list_box">
                                <property name="selection-mode">none</property>
                                <property name="css-classes">boxed-list</property>
                              </object>
                            </child>
                            <child>
                              <object class="GtkButton" id="add_label_button">
                                <property name="label">Add Label</property>
                                <property name="margin-top">8</property>
                                <property name="halign">start</property>
                                <property name="css-classes">flat</property>
                              </object>
                            </child>
                          </object>
                        </child>

                        <!-- Extras section -->
                        <child>
                          <object class="AdwPreferencesGroup" id="extras_group">
                            <property name="title">Extra Fields</property>
                            <property name="description">Other keys in the compose file, which are kept as they are</property>
                            <child>
                              <object class="GtkListBox" id="extras_list_box">
                                <property name="selection-mode">none</property>
                                <property name="css-classes">boxed-list</property>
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
    pub(crate) struct ComposeServiceEditorPage {
        #[template_child]
        pub(super) name_entry: gtk::TemplateChild<adw::EntryRow>,
        #[template_child]
        pub(super) image_entry: gtk::TemplateChild<adw::EntryRow>,
        #[template_child]
        pub(super) container_name_entry: gtk::TemplateChild<adw::EntryRow>,
        #[template_child]
        pub(super) restart_combo: gtk::TemplateChild<adw::ComboRow>,
        #[template_child]
        pub(super) ports_list_box: gtk::TemplateChild<gtk::ListBox>,
        #[template_child]
        pub(super) volumes_list_box: gtk::TemplateChild<gtk::ListBox>,
        #[template_child]
        pub(super) env_list_box: gtk::TemplateChild<gtk::ListBox>,
        #[template_child]
        pub(super) labels_list_box: gtk::TemplateChild<gtk::ListBox>,
        #[template_child]
        pub(super) extras_list_box: gtk::TemplateChild<gtk::ListBox>,
        #[template_child]
        pub(super) add_port_button: gtk::TemplateChild<gtk::Button>,
        #[template_child]
        pub(super) add_volume_button: gtk::TemplateChild<gtk::Button>,
        #[template_child]
        pub(super) add_env_button: gtk::TemplateChild<gtk::Button>,
        #[template_child]
        pub(super) add_label_button: gtk::TemplateChild<gtk::Button>,
        #[template_child]
        pub(super) networks_group: gtk::TemplateChild<adw::PreferencesGroup>,
        #[template_child]
        pub(super) dependencies_group: gtk::TemplateChild<adw::PreferencesGroup>,
        #[template_child]
        pub(super) route_row: gtk::TemplateChild<adw::ExpanderRow>,
        #[template_child]
        pub(super) route_host_entry: gtk::TemplateChild<adw::EntryRow>,
        #[template_child]
        pub(super) route_port_entry: gtk::TemplateChild<adw::EntryRow>,
        #[template_child]
        pub(super) route_network_combo: gtk::TemplateChild<adw::ComboRow>,
        #[template_child]
        pub(super) route_entry_points_entry: gtk::TemplateChild<adw::EntryRow>,
        #[template_child]
        pub(super) route_tls_row: gtk::TemplateChild<adw::SwitchRow>,
        #[template_child]
        pub(super) route_cert_resolver_entry: gtk::TemplateChild<adw::EntryRow>,
        #[template_child]
        pub(super) extras_group: gtk::TemplateChild<adw::PreferencesGroup>,
        #[template_child]
        pub(super) save_button: gtk::TemplateChild<gtk::Button>,
        #[property(get, set, construct_only)]
        pub(super) stack: glib::WeakRef<model::Stack>,
        /// The service in the plan of the stack. Not set for a new one.
        #[property(get, set, construct_only, nullable)]
        pub(super) service_name: RefCell<Option<String>>,
        pub(super) environment: OnceCell<gio::ListStore>,
        pub(super) labels: OnceCell<gio::ListStore>,
        /// The switches for the networks, by name.
        pub(super) network_rows: RefCell<Vec<(String, adw::SwitchRow)>>,
        /// The switches for the services that this one depends on, by name.
        pub(super) dependency_rows: RefCell<Vec<(String, adw::SwitchRow)>>,
        /// The choices for the network of Traefik, by their name in Docker.
        pub(super) route_networks: RefCell<Vec<Option<String>>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for ComposeServiceEditorPage {
        const NAME: &'static str = "StacksComposeServiceEditorPage";
        type Type = super::ComposeServiceEditorPage;
        type ParentType = adw::NavigationPage;

        fn class_init(klass: &mut Self::Class) {
            klass.bind_template();
        }

        fn instance_init(obj: &glib::subclass::InitializingObject<Self>) {
            obj.init_template();
        }
    }

    impl ObjectImpl for ComposeServiceEditorPage {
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

            for (store, list_box, button) in [
                (&self.environment, &self.env_list_box, &self.add_env_button),
                (&self.labels, &self.labels_list_box, &self.add_label_button),
            ] {
                let store = store.get_or_init(gio::ListStore::new::<model::KeyVal>);
                list_box.bind_model(Some(store), |item| {
                    view::KeyValRow::from(item.downcast_ref::<model::KeyVal>().unwrap()).upcast()
                });
                store
                    .bind_property("n-items", &**list_box, "visible")
                    .transform_to(|_, len: u32| Some(len > 0))
                    .sync_create()
                    .build();
                button.connect_clicked(glib::clone!(
                    #[weak]
                    store,
                    move |_| add_key_val(&store, "", "")
                ));
            }

            self.add_port_button.connect_clicked(glib::clone!(
                #[weak(rename_to = page)]
                self,
                move |_| page.add_port(&view::ComposePortRow::new())
            ));
            self.add_volume_button.connect_clicked(glib::clone!(
                #[weak(rename_to = page)]
                self,
                move |_| page.add_volume(&view::ComposeVolumeRow::new())
            ));
            self.save_button.connect_clicked(glib::clone!(
                #[weak(rename_to = page)]
                self,
                move |_| page.on_save()
            ));

            self.show_service();
        }
    }

    impl WidgetImpl for ComposeServiceEditorPage {}
    impl adw::subclass::navigation_page::NavigationPageImpl for ComposeServiceEditorPage {}

    impl ComposeServiceEditorPage {
        /// The service as it is in the plan, or an empty one.
        fn service(&self) -> Option<ComposeService> {
            match self.obj().service_name() {
                Some(name) => self
                    .obj()
                    .stack()?
                    .read_plan_state(|plan| plan.get_service(&name).cloned())?,
                None => Some(ComposeService::new("", "")),
            }
        }

        fn show_service(&self) {
            match self.obj().service_name() {
                Some(name) => {
                    self.obj().set_title(&name);
                    self.name_entry.set_text(&name);
                }
                None => {
                    self.obj().set_title(&gettext("Add Service"));
                    self.save_button.set_label(&gettext("Add"));
                }
            }

            let Some(service) = self.service() else {
                return;
            };
            let form = ServiceForm::from(&service);

            self.image_entry.set_text(&form.image);
            self.container_name_entry.set_text(&form.container_name);

            let mut policies = vec![gettext("Not Set")];
            policies.extend(RESTART_POLICIES.iter().map(|policy| (*policy).to_owned()));
            // There are others, such as `on-failure:3`.
            if let Some(restart) = &form.restart
                && !RESTART_POLICIES.contains(&restart.as_str())
            {
                policies.push(restart.clone());
            }
            let selected = form
                .restart
                .and_then(|restart| policies.iter().skip(1).position(|p| *p == restart))
                .map_or(0, |position| position + 1);
            let policies: Vec<_> = policies.iter().map(String::as_str).collect();
            self.restart_combo
                .set_model(Some(&gtk::StringList::new(&policies)));
            self.restart_combo.set_selected(selected as u32);

            // The entries only have room for the short notation.
            let is_long = |entry: &Entry| matches!(entry, Entry::Long(_));
            let tooltip = gettext("This entry has options that can only be changed in the file");
            for (spec, entry) in form.ports.iter().zip(&service.ports) {
                let row = view::ComposePortRow::with_spec(spec);
                if is_long(entry) {
                    row.set_read_only(&tooltip);
                }
                self.add_port(&row);
            }
            for (spec, entry) in form.volumes.iter().zip(&service.volumes) {
                let row = view::ComposeVolumeRow::with_spec(spec);
                if is_long(entry) {
                    row.set_read_only(&tooltip);
                }
                self.add_volume(&row);
            }
            update_visibility(&self.ports_list_box);
            update_visibility(&self.volumes_list_box);

            for (pairs, store) in [
                (&form.environment, &self.environment),
                (&form.labels, &self.labels),
            ] {
                for (key, value) in pairs {
                    add_key_val(store.get().unwrap(), key, value);
                }
            }

            self.show_networks(&service);
            self.show_dependencies(&service);
            self.show_route(&service, form.route.as_ref());

            let others = [
                ("build", service.build.is_some()),
                ("command", service.command.is_some()),
                ("entrypoint", service.entrypoint.is_some()),
            ];
            others
                .into_iter()
                .filter(|(_, is_set)| *is_set)
                .map(|(name, _)| name)
                .chain(service.extras.keys().map(String::as_str))
                .for_each(|name| {
                    self.extras_list_box
                        .append(&view::ComposeExtraFieldRow::with_field(name));
                });
            self.extras_group
                .set_visible(self.extras_list_box.first_child().is_some());
        }

        fn show_networks(&self, service: &ComposeService) {
            if !service.can_join_networks() {
                self.networks_group.set_description(Some(&gettext(
                    "The service has a “network_mode”, so it can’t join networks",
                )));
                return;
            }
            let joined = service.joined_networks();
            let networks = self
                .read_plan(|plan| {
                    let mut networks: Vec<_> = plan
                        .network_names()
                        .into_iter()
                        .map(|name| {
                            let members = plan.members(&name).join(", ");
                            (name, members)
                        })
                        .collect();
                    // The definition may be missing.
                    for name in &joined {
                        if !networks.iter().any(|(known, _)| known == name) {
                            networks.push((name.clone(), String::new()));
                        }
                    }
                    networks
                })
                .unwrap_or_default();

            for (name, members) in networks {
                let row = adw::SwitchRow::builder()
                    .use_markup(false)
                    .title(&name)
                    .subtitle(members)
                    .active(joined.contains(&name))
                    .build();
                row.connect_active_notify(glib::clone!(
                    #[weak(rename_to = page)]
                    self,
                    move |_| {
                        // This is what Docker Compose does with a service that names no network.
                        if page.networks().is_empty() {
                            page.join_network(DEFAULT_NETWORK);
                        }
                    }
                ));
                self.networks_group.add(&row);
                self.network_rows.borrow_mut().push((name, row));
            }
        }

        fn networks(&self) -> Vec<String> {
            active_names(&self.network_rows)
        }

        fn show_dependencies(&self, service: &ComposeService) {
            let own_name = self.obj().service_name().unwrap_or_default();
            let is_project = self.is_project();
            let dependencies: Vec<_> = service.depends_on.iter().cloned().collect();

            // The names, and whether they wait for this service.
            let mut others = self
                .read_plan(|plan| {
                    plan.working
                        .services
                        .iter()
                        .filter(|(name, _)| **name != own_name)
                        // Docker Compose runs the files of a nested stack one by one.
                        .filter(|(_, other)| {
                            is_project
                                || (other.compose_file.is_some()
                                    && other.compose_file == service.compose_file)
                        })
                        .map(|(name, _)| (name.clone(), plan.waits_for(name, &own_name)))
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            // The definition may be missing.
            let known = others.len();
            for name in &dependencies {
                if !others.iter().any(|(other, _)| other == name) {
                    others.push((name.clone(), false));
                }
            }
            self.dependencies_group.set_visible(!others.is_empty());

            for (i, (name, is_waiting)) in others.into_iter().enumerate() {
                let is_active = dependencies.contains(&name);
                let condition = match &service.depends_on {
                    Names::Map(options) => options
                        .get(&name)
                        .and_then(|options| options.get("condition"))
                        .and_then(|condition| condition.as_str()),
                    Names::List(_) => None,
                };
                let subtitle = match condition {
                    _ if i >= known => gettext("Not found in the compose file"),
                    _ if is_waiting => gettext("Is started after this service"),
                    Some("service_healthy") => gettext("Has to be healthy"),
                    Some("service_completed_successfully") => gettext("Has to be finished"),
                    _ => String::new(),
                };
                let row = adw::SwitchRow::builder()
                    .use_markup(false)
                    .title(&name)
                    .subtitle(subtitle)
                    .active(is_active)
                    // Docker Compose refuses services that wait for each other.
                    .sensitive(is_active || !is_waiting)
                    .build();
                self.dependencies_group.add(&row);
                self.dependency_rows.borrow_mut().push((name, row));
            }
        }

        fn join_network(&self, name: &str) {
            let row = self
                .network_rows
                .borrow()
                .iter()
                .find(|(network, _)| network == name)
                .map(|(_, row)| row.clone());
            if let Some(row) = row {
                row.set_active(true);
            }
        }

        fn show_route(&self, service: &ComposeService, route: Option<&Route>) {
            if Routing::parse(&service.labels) == Routing::Custom {
                self.route_row.set_sensitive(false);
                self.route_row.set_subtitle(&gettext(
                    "The service has its own Traefik labels, which can be changed below",
                ));
                return;
            }

            let is_project = self.is_project();
            let mut choices = vec![(gettext("Chosen by Traefik"), None)];
            if service.can_join_networks() {
                choices.extend(
                    self.read_plan(|plan| {
                        plan.network_names()
                            .into_iter()
                            // The folders of a nested stack have a default network each.
                            .filter(|name| is_project || name != DEFAULT_NETWORK)
                            .map(|name| {
                                let docker_name = plan.docker_network_name(&name);
                                (name, Some(docker_name))
                            })
                            .collect::<Vec<_>>()
                    })
                    .unwrap_or_default(),
                );
            }
            if let Some(network) = route.and_then(|route| route.network.as_ref())
                && !choices
                    .iter()
                    .any(|(_, name)| name.as_ref() == Some(network))
            {
                choices.push((network.clone(), Some(network.clone())));
            }
            let names: Vec<_> = choices.iter().map(|(name, _)| name.as_str()).collect();
            self.route_network_combo
                .set_model(Some(&gtk::StringList::new(&names)));
            self.route_networks
                .replace(choices.into_iter().map(|(_, name)| name).collect());

            if let Some(route) = route {
                self.fill_route(route);
                self.route_row.set_enable_expansion(true);
            }
            self.route_row.connect_enable_expansion_notify(glib::clone!(
                #[weak(rename_to = page)]
                self,
                move |row| {
                    if row.enables_expansion() && page.route_host_entry.text().is_empty() {
                        page.suggest_route();
                    }
                }
            ));
            self.route_network_combo
                .connect_selected_notify(glib::clone!(
                    #[weak(rename_to = page)]
                    self,
                    move |_| {
                        if let Some(network) = page.route_network() {
                            page.join_network(&network);
                        }
                    }
                ));
        }

        fn fill_route(&self, route: &Route) {
            self.route_host_entry.set_text(&route.host);
            self.route_port_entry.set_text(&route.port);
            self.route_entry_points_entry.set_text(&route.entry_points);
            self.route_tls_row.set_active(route.tls);
            self.route_cert_resolver_entry
                .set_text(&route.cert_resolver);
            let selected = self
                .route_networks
                .borrow()
                .iter()
                .position(|network| *network == route.network)
                .unwrap_or_default();
            self.route_network_combo.set_selected(selected as u32);
        }

        fn suggest_route(&self) {
            let name = self.name_entry.text().trim().to_owned();
            let ports = specs(&self.ports_list_box, view::ComposePortRow::to_spec);
            let is_project = self.is_project();
            if let Some(route) =
                self.read_plan(|plan| Route::suggest(plan, &name, &ports, is_project))
            {
                self.fill_route(&route);
            }
        }

        fn route(&self) -> Option<Route> {
            let text = |entry: &adw::EntryRow| entry.text().trim().to_owned();
            self.route_row.enables_expansion().then(|| Route {
                host: text(&self.route_host_entry),
                port: text(&self.route_port_entry),
                entry_points: text(&self.route_entry_points_entry),
                tls: self.route_tls_row.is_active(),
                cert_resolver: text(&self.route_cert_resolver_entry),
                network: self
                    .route_networks
                    .borrow()
                    .get(self.route_network_combo.selected() as usize)
                    .cloned()
                    .flatten(),
            })
        }

        /// The network of the stack over which Traefik reaches the service, if it was chosen.
        fn route_network(&self) -> Option<String> {
            let docker_name = self.route()?.network?;
            self.read_plan(|plan| {
                plan.network_names()
                    .into_iter()
                    .find(|name| plan.docker_network_name(name) == docker_name)
            })?
        }

        /// Whether all services of the stack belong to the same project.
        fn is_project(&self) -> bool {
            self.obj()
                .stack()
                .is_some_and(|stack| stack.layout() != StackLayout::Nested)
        }

        fn read_plan<R>(&self, f: impl FnOnce(&PlanState) -> R) -> Option<R> {
            self.obj().stack()?.read_plan_state(f)
        }

        fn add_port(&self, row: &view::ComposePortRow) {
            add_row(&self.ports_list_box, row.upcast_ref(), &row.remove_button());
        }

        fn add_volume(&self, row: &view::ComposeVolumeRow) {
            // The folder of a new service has the name of the service, which isn't known yet.
            if let Some(file) = self.service().and_then(|service| service.compose_file)
                && let Some(dir) = file.parent()
            {
                row.set_base_dir(dir.to_owned());
            }
            add_row(
                &self.volumes_list_box,
                row.upcast_ref(),
                &row.remove_button(),
            );
        }

        fn form(&self) -> ServiceForm {
            let pairs = |store: &OnceCell<gio::ListStore>| {
                store
                    .get()
                    .unwrap()
                    .iter::<model::KeyVal>()
                    .map(Result::unwrap)
                    .map(|pair| (pair.key().trim().to_owned(), pair.value()))
                    .filter(|(key, value)| !key.is_empty() || !value.is_empty())
                    .collect()
            };
            ServiceForm {
                image: self.image_entry.text().into(),
                container_name: self.container_name_entry.text().into(),
                restart: self
                    .restart_combo
                    .selected_item()
                    .and_downcast::<gtk::StringObject>()
                    .filter(|_| self.restart_combo.selected() != 0)
                    .map(|item| item.string().into()),
                ports: specs(&self.ports_list_box, view::ComposePortRow::to_spec),
                volumes: specs(&self.volumes_list_box, view::ComposeVolumeRow::to_spec),
                environment: pairs(&self.environment),
                labels: pairs(&self.labels),
                networks: self.networks(),
                depends_on: active_names(&self.dependency_rows),
                route: self.route(),
            }
        }

        fn on_save(&self) {
            match self.apply() {
                Ok(applied) => {
                    let navigation_view = utils::navigation_view(&*self.obj());
                    navigation_view.pop();
                    if let Some((traefik, network)) = applied.connected {
                        utils::show_toast(
                            &navigation_view,
                            utils::escape(&gettext!(
                                "“{}” was added to the network “{}”, too",
                                traefik,
                                network
                            )),
                        );
                    }
                    if !applied.mentions.is_empty() {
                        let dialog = adw::AlertDialog::builder()
                            .heading(gettext("Check Other Services"))
                            .body(gettext!(
                                "The old name “{}” is still in the environment, command or health \
                                 check of: {}\n\nWhere it is used as the host name, change it \
                                 to “{}”.",
                                applied.old_name,
                                applied.mentions.join(", "),
                                applied.name
                            ))
                            .build();
                        dialog.add_response("close", &gettext("_Close"));
                        dialog.present(Some(&navigation_view));
                    }
                }
                Err(e) => utils::show_toast(&*self.obj(), utils::escape(&format!("{e:#}"))),
            }
        }

        /// Take over what was entered into the plan of the stack.
        fn apply(&self) -> Result<Applied> {
            let stack = self.obj().stack().context("The stack is gone")?;
            let mut service = self.service().context("The service is gone")?;

            let name = self.name_entry.text().trim().to_owned();
            let old_name = self.obj().service_name();
            if old_name.is_none() {
                self.read_plan(|plan| plan.check_new_name(&name))
                    .context("The stack can't be edited")??;
            }
            service.name = name.clone();

            let form = self.form();
            let network = self.route_network();
            if let Some(network) = &network {
                ensure!(
                    form.networks.contains(network),
                    "Traefik can only reach the service if it is in the network “{network}”"
                );
            }
            let service = form.apply(&service)?;
            stack
                .with_plan_state(|plan| {
                    let mut mentions = Vec::new();
                    match &old_name {
                        Some(old_name) => {
                            plan.rename(old_name, &name)?;
                            if *old_name != name {
                                mentions = plan
                                    .mentions(old_name, &name)
                                    .into_iter()
                                    .map(str::to_owned)
                                    .collect();
                            }
                            plan.apply_edit(ServiceEdit::Modify(name.clone(), service));
                        }
                        None => plan.apply_edit(ServiceEdit::Add(name.clone(), service)),
                    }
                    let connected = network
                        .and_then(|network| Some((plan.connect_traefik(&network)?, network)));
                    Ok(Applied {
                        old_name: old_name.unwrap_or_default(),
                        name,
                        mentions,
                        connected,
                    })
                })
                .context("The stack can't be edited")?
        }
    }

    /// What else there is to know about a change.
    struct Applied {
        old_name: String,
        name: String,
        /// Other services that still have the old name in their settings.
        mentions: Vec<String>,
        /// The service of Traefik and the network if it had to be connected to it.
        connected: Option<(String, String)>,
    }

    fn add_row(list_box: &gtk::ListBox, row: &gtk::Widget, remove_button: &gtk::Button) {
        list_box.append(row);
        update_visibility(list_box);

        remove_button.connect_clicked(glib::clone!(
            #[weak]
            list_box,
            #[weak]
            row,
            move |_| {
                list_box.remove(&row);
                update_visibility(&list_box);
            }
        ));
    }

    fn update_visibility(list_box: &gtk::ListBox) {
        list_box.set_visible(list_box.first_child().is_some());
    }

    /// The names of the switches that are on.
    fn active_names(rows: &RefCell<Vec<(String, adw::SwitchRow)>>) -> Vec<String> {
        rows.borrow()
            .iter()
            .filter(|(_, row)| row.is_active())
            .map(|(name, _)| name.clone())
            .collect()
    }

    /// What was entered into the rows, without the empty ones.
    fn specs<W: IsA<gtk::Widget>>(list_box: &gtk::ListBox, spec: fn(&W) -> String) -> Vec<String> {
        utils::ChildIter::from(list_box)
            .filter_map(|child| child.downcast::<W>().ok())
            .map(|row| spec(&row))
            .filter(|spec| !spec.is_empty())
            .collect()
    }

    fn add_key_val(store: &gio::ListStore, key: &str, value: &str) {
        let pair = model::KeyVal::default();
        pair.set_key(key);
        pair.set_value(value);
        pair.connect_remove_request(glib::clone!(
            #[weak]
            store,
            move |pair| {
                if let Some(position) = store.find(pair) {
                    store.remove(position);
                }
            }
        ));
        store.append(&pair);
    }
}

glib::wrapper! {
    pub(crate) struct ComposeServiceEditorPage(ObjectSubclass<imp::ComposeServiceEditorPage>)
        @extends adw::NavigationPage, gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl ComposeServiceEditorPage {
    /// Edit a service in the plan of the stack, or add a new one if there is no name.
    pub fn new(stack: &model::Stack, service_name: Option<&str>) -> Self {
        glib::Object::builder()
            .property("stack", stack)
            .property("service-name", service_name)
            .build()
    }
}
