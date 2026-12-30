use std::cell::RefCell;
use std::path::PathBuf;

use gettextrs::gettext;
use gtk::gio;
use gtk::glib;
use gtk::glib::subclass::prelude::*;
use gtk::prelude::*;
use gtk::subclass::prelude::*;

use crate::compose::form;

/// The first one is the default and isn't written.
const OPTIONS: &[&str] = &["rw", "ro", "z", "Z"];

mod imp {
    use super::*;

    #[derive(Debug, Default, gtk::CompositeTemplate)]
    #[template(string = r#"
    <interface>
      <template class="StacksComposeVolumeRow" parent="GtkListBoxRow">
        <property name="activatable">false</property>
        <child>
          <object class="GtkBox">
            <property name="orientation">horizontal</property>
            <property name="spacing">8</property>
            <property name="margin-top">8</property>
            <property name="margin-bottom">8</property>
            <property name="margin-start">12</property>
            <property name="margin-end">12</property>
            <child>
              <object class="GtkImage">
                <property name="icon-name">drive-harddisk-symbolic</property>
                <property name="valign">center</property>
                <property name="css-classes">dim-label</property>
              </object>
            </child>
            <child>
              <object class="GtkEntry" id="host_path_entry">
                <property name="placeholder-text">Host path</property>
                <property name="hexpand">true</property>
              </object>
            </child>
            <child>
              <object class="GtkLabel">
                <property name="label">→</property>
                <property name="css-classes">dim-label</property>
              </object>
            </child>
            <child>
              <object class="GtkEntry" id="container_path_entry">
                <property name="placeholder-text">Container path</property>
                <property name="hexpand">true</property>
              </object>
            </child>
            <child>
              <object class="GtkDropDown" id="options_dropdown">
                <property name="valign">center</property>
                <property name="tooltip-text">Mount options</property>
              </object>
            </child>
            <child>
              <object class="GtkButton" id="browse_button">
                <property name="icon-name">folder-open-symbolic</property>
                <property name="valign">center</property>
                <property name="tooltip-text">Browse…</property>
                <property name="css-classes">flat</property>
              </object>
            </child>
            <child>
              <object class="GtkButton" id="remove_button">
                <property name="icon-name">user-trash-symbolic</property>
                <property name="valign">center</property>
                <property name="tooltip-text">Remove</property>
                <property name="css-classes">flat&#10;destructive-action</property>
              </object>
            </child>
          </object>
        </child>
      </template>
    </interface>
    "#)]
    pub(crate) struct ComposeVolumeRow {
        #[template_child]
        pub(super) host_path_entry: gtk::TemplateChild<gtk::Entry>,
        #[template_child]
        pub(super) container_path_entry: gtk::TemplateChild<gtk::Entry>,
        #[template_child]
        pub(super) options_dropdown: gtk::TemplateChild<gtk::DropDown>,
        #[template_child]
        pub(super) browse_button: gtk::TemplateChild<gtk::Button>,
        #[template_child]
        pub(super) remove_button: gtk::TemplateChild<gtk::Button>,
        pub(super) base_dir: RefCell<Option<PathBuf>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for ComposeVolumeRow {
        const NAME: &'static str = "StacksComposeVolumeRow";
        type Type = super::ComposeVolumeRow;
        type ParentType = gtk::ListBoxRow;

        fn class_init(klass: &mut Self::Class) {
            klass.bind_template();
        }

        fn instance_init(obj: &glib::subclass::InitializingObject<Self>) {
            obj.init_template();
        }
    }

    impl ObjectImpl for ComposeVolumeRow {
        fn constructed(&self) {
            self.parent_constructed();

            self.options_dropdown
                .set_model(Some(&gtk::StringList::new(OPTIONS)));
            self.browse_button.connect_clicked(glib::clone!(
                #[weak(rename_to = row)]
                self.obj(),
                move |_| {
                    glib::spawn_future_local(async move { row.browse().await });
                }
            ));
        }
    }

    impl WidgetImpl for ComposeVolumeRow {}
    impl ListBoxRowImpl for ComposeVolumeRow {}
}

glib::wrapper! {
    pub(crate) struct ComposeVolumeRow(ObjectSubclass<imp::ComposeVolumeRow>)
        @extends gtk::ListBoxRow, gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget, gtk::Actionable;
}

impl ComposeVolumeRow {
    pub fn new() -> Self {
        glib::Object::new()
    }

    /// Create a row for a volume in short notation.
    pub fn with_spec(spec: &str) -> Self {
        let row = Self::new();
        let imp = row.imp();
        let (host, container, options) = form::split_volume(spec);
        imp.host_path_entry.set_text(host);
        imp.container_path_entry.set_text(container);

        if !options.is_empty() {
            let position = match OPTIONS.iter().position(|known| *known == options) {
                Some(position) => position as u32,
                None => {
                    let model = imp.options_dropdown.model();
                    let model = model.and_downcast::<gtk::StringList>().unwrap();
                    model.append(options);
                    model.n_items() - 1
                }
            };
            imp.options_dropdown.set_selected(position);
        }
        row
    }

    /// Get the volume in short notation. It is empty if nothing was entered.
    pub fn to_spec(&self) -> String {
        let imp = self.imp();
        let options = imp
            .options_dropdown
            .selected_item()
            .and_downcast::<gtk::StringObject>()
            .filter(|_| imp.options_dropdown.selected() != 0)
            .map(|item| item.string())
            .unwrap_or_default();
        form::join_volume(
            imp.host_path_entry.text().trim(),
            imp.container_path_entry.text().trim(),
            &options,
        )
    }

    /// Set the folder that relative host paths start from.
    pub fn set_base_dir(&self, dir: PathBuf) {
        self.imp().base_dir.replace(Some(dir));
    }

    /// Only allow to remove the volume, but not to change it.
    pub fn set_read_only(&self, tooltip: &str) {
        let imp = self.imp();
        imp.host_path_entry.set_sensitive(false);
        imp.container_path_entry.set_sensitive(false);
        imp.options_dropdown.set_sensitive(false);
        imp.browse_button.set_sensitive(false);
        self.set_tooltip_text(Some(tooltip));
    }

    pub fn remove_button(&self) -> gtk::Button {
        self.imp().remove_button.get()
    }

    async fn browse(&self) {
        let dialog = gtk::FileDialog::builder()
            .title(gettext("Select Folder"))
            .modal(true)
            .build();
        let base_dir = self.imp().base_dir.borrow().clone();
        if let Some(dir) = base_dir.as_ref().filter(|dir| dir.exists()) {
            dialog.set_initial_folder(Some(&gio::File::for_path(dir)));
        }

        let window = self.root().and_downcast::<gtk::Window>();
        let Ok(folder) = dialog.select_folder_future(window.as_ref()).await else {
            return;
        };
        if let Some(path) = folder.path() {
            // Relative paths keep working when the stack is moved.
            let path = match base_dir.and_then(|dir| Some(path.strip_prefix(dir).ok()?.to_owned()))
            {
                Some(relative) => format!("./{}", relative.display()),
                None => path.display().to_string(),
            };
            self.imp().host_path_entry.set_text(&path);
        }
    }
}
