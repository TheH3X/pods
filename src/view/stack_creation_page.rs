use std::cell::RefCell;

use adw::prelude::*;
use adw::subclass::prelude::*;
use anyhow::Context;
use anyhow::Result;
use gettextrs::gettext;
use gtk::gio;
use gtk::glib;
use gtk::glib::Properties;

use crate::model;
use crate::utils;
use crate::view;

mod imp {
    use super::*;

    #[derive(Debug, Default, Properties, gtk::CompositeTemplate)]
    #[properties(wrapper_type = super::StackCreationPage)]
    #[template(string = r#"
    <interface>
      <template class="StacksStackCreationPage" parent="AdwNavigationPage">
        <property name="title">New Stack</property>
        <child>
          <object class="GtkBox">
            <property name="orientation">vertical</property>
            <child>
              <object class="AdwHeaderBar">
                <child type="end">
                  <object class="GtkButton" id="create_button">
                    <property name="label">Create</property>
                    <property name="css-classes">suggested-action</property>
                  </object>
                </child>
              </object>
            </child>
            <child>
              <object class="AdwPreferencesPage">
                <child>
                  <object class="AdwPreferencesGroup">
                    <property name="description">The stack gets a folder with a parent compose file. Every service that you add to it gets a folder of its own in there.</property>
                    <child>
                      <object class="AdwEntryRow" id="name_entry">
                        <property name="title">Name</property>
                      </object>
                    </child>
                    <child>
                      <object class="AdwActionRow" id="location_row">
                        <property name="title">Location</property>
                        <property name="use-markup">false</property>
                        <property name="css-classes">property</property>
                        <child>
                          <object class="GtkButton" id="location_button">
                            <property name="icon-name">folder-open-symbolic</property>
                            <property name="tooltip-text">Choose Folder</property>
                            <property name="valign">center</property>
                            <property name="css-classes">flat</property>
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
    pub(crate) struct StackCreationPage {
        #[template_child]
        pub(super) create_button: gtk::TemplateChild<gtk::Button>,
        #[template_child]
        pub(super) name_entry: gtk::TemplateChild<adw::EntryRow>,
        #[template_child]
        pub(super) location_row: gtk::TemplateChild<adw::ActionRow>,
        #[template_child]
        pub(super) location_button: gtk::TemplateChild<gtk::Button>,
        #[property(get, set, construct_only)]
        pub(super) stack_manager: glib::WeakRef<model::StackManager>,
        /// The directory in which the folder of the stack is created.
        pub(super) location: RefCell<String>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for StackCreationPage {
        const NAME: &'static str = "StacksStackCreationPage";
        type Type = super::StackCreationPage;
        type ParentType = adw::NavigationPage;

        fn class_init(klass: &mut Self::Class) {
            klass.bind_template();
        }

        fn instance_init(obj: &glib::subclass::InitializingObject<Self>) {
            obj.init_template();
        }
    }

    impl ObjectImpl for StackCreationPage {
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

            if let Some(manager) = self.obj().stack_manager() {
                self.set_location(manager.root_path().unwrap_or_else(|| {
                    model::StackManager::default_root()
                        .to_string_lossy()
                        .into_owned()
                }));
                // The list only shows the stacks of one directory, so the others would disappear.
                self.location_button
                    .set_visible(manager.stack_list().is_empty());
            }

            self.obj().connect_shown(|page| {
                page.imp().name_entry.grab_focus();
            });
            self.location_button.connect_clicked(glib::clone!(
                #[weak(rename_to = page)]
                self,
                move |_| {
                    glib::spawn_future_local(async move { page.choose_location().await });
                }
            ));
            self.create_button.connect_clicked(glib::clone!(
                #[weak(rename_to = page)]
                self,
                move |_| page.on_create()
            ));
            self.name_entry.connect_entry_activated(glib::clone!(
                #[weak(rename_to = page)]
                self,
                move |_| page.on_create()
            ));
        }
    }

    impl WidgetImpl for StackCreationPage {}
    impl adw::subclass::navigation_page::NavigationPageImpl for StackCreationPage {}

    impl StackCreationPage {
        fn set_location(&self, path: String) {
            self.location_row.set_subtitle(&path);
            self.location.replace(path);
        }

        async fn choose_location(&self) {
            let dialog = gtk::FileDialog::builder()
                .title(gettext("Select Folder for Stacks"))
                .modal(true)
                .build();
            // It can't start in a directory that doesn't exist yet.
            let current = gio::File::for_path(&*self.location.borrow());
            if current.query_exists(gio::Cancellable::NONE) {
                dialog.set_initial_folder(Some(&current));
            }

            let window = self.obj().root().and_downcast::<gtk::Window>();
            if let Ok(folder) = dialog.select_folder_future(window.as_ref()).await
                && let Some(path) = folder.path()
            {
                self.set_location(path.to_string_lossy().into_owned());
            }
        }

        fn on_create(&self) {
            let stack = match self.create() {
                Ok(stack) => stack,
                Err(e) => {
                    log::error!("Error creating stack: {e:#}");
                    utils::show_toast(&*self.obj(), utils::escape(&format!("{e:#}")));
                    return;
                }
            };

            // Saving goes back to the page of the stack, where it can be started.
            let details_page = view::StackDetailsPage::new();
            details_page.set_stack(Some(&stack));
            let editor_page = view::StackEditorPage::new();
            editor_page.set_stack(Some(&stack));

            let navigation_view = utils::navigation_view(&*self.obj());
            let mut pages: Vec<_> = navigation_view
                .navigation_stack()
                .iter::<adw::NavigationPage>()
                .map(Result::unwrap)
                .filter(|page| page != self.obj().upcast_ref::<adw::NavigationPage>())
                .collect();
            pages.extend([details_page.upcast(), editor_page.upcast()]);
            navigation_view.replace(&pages);
            utils::show_toast(
                &navigation_view,
                utils::escape(&gettext!(
                    "Stack “{}” created. Add its first service.",
                    stack.name()
                )),
            );
        }

        fn create(&self) -> Result<model::Stack> {
            self.obj()
                .stack_manager()
                .context("The connection is gone")?
                .create_stack(&self.location.borrow(), self.name_entry.text().trim())
        }
    }
}

glib::wrapper! {
    pub(crate) struct StackCreationPage(ObjectSubclass<imp::StackCreationPage>)
        @extends adw::NavigationPage, gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl StackCreationPage {
    pub fn new(stack_manager: &model::StackManager) -> Self {
        glib::Object::builder()
            .property("stack-manager", stack_manager)
            .build()
    }
}
