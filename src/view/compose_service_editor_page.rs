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

use crate::compose::deploy;
use crate::compose::form::ServiceForm;
use crate::compose::models::ComposeService;
use crate::compose::plan::ServiceEdit;
use crate::compose::syntax::Entry;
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
                                <property name="visible">false</property>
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

                        <!-- Labels section -->
                        <child>
                          <object class="AdwPreferencesGroup">
                            <property name="title">Labels</property>
                            <property name="description">Container labels (including dashboard &amp;amp; proxy profiles)</property>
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
                Some(name) => self.obj().set_title(&name),
                None => {
                    self.obj().set_title(&gettext("Add Service"));
                    self.save_button.set_label(&gettext("Add"));
                    self.name_entry.set_visible(true);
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

            let others = [
                ("build", service.build.is_some()),
                ("command", service.command.is_some()),
                ("entrypoint", service.entrypoint.is_some()),
                ("depends_on", !service.depends_on.is_empty()),
                ("networks", !service.networks.is_empty()),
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
            let mut service = self.service().context("The service is gone")?;

            let name = match self.obj().service_name() {
                Some(name) => name,
                None => {
                    let name = self.name_entry.text().trim().to_owned();
                    ensure!(!name.is_empty(), "The service needs a name");
                    ensure!(
                        deploy::is_valid_name(&name),
                        "The name may only have letters, digits, “.”, “_” and “-”"
                    );
                    ensure!(
                        stack.read_plan_state(|plan| plan.get_service(&name).is_none())
                            == Some(true),
                        "The stack already has a service “{name}”"
                    );
                    service.name = name.clone();
                    name
                }
            };

            let service = self.form().apply(&service)?;
            let edit = match self.obj().service_name() {
                Some(_) => ServiceEdit::Modify(name, service),
                None => ServiceEdit::Add(name, service),
            };
            stack.with_plan_state(|plan| plan.apply_edit(edit));
            Ok(())
        }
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
