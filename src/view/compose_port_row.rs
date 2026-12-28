use gtk::glib;
use gtk::glib::subclass::prelude::*;
use gtk::prelude::*;
use gtk::subclass::prelude::*;

use crate::compose::form;

mod imp {
    use super::*;

    #[derive(Debug, Default, gtk::CompositeTemplate)]
    #[template(string = r#"
    <interface>
      <template class="StacksComposePortRow" parent="GtkListBoxRow">
        <property name="activatable">false</property>
        <child>
          <object class="GtkBox">
            <property name="orientation">horizontal</property>
            <property name="spacing">12</property>
            <property name="margin-top">12</property>
            <property name="margin-bottom">12</property>
            <property name="margin-start">12</property>
            <property name="margin-end">12</property>
            <child>
              <object class="GtkEntry" id="host_port_entry">
                <property name="placeholder-text">Host</property>
                <property name="hexpand">true</property>
              </object>
            </child>
            <child>
              <object class="GtkLabel">
                <property name="label">:</property>
              </object>
            </child>
            <child>
              <object class="GtkEntry" id="container_port_entry">
                <property name="placeholder-text">Container</property>
                <property name="hexpand">true</property>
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
    pub(crate) struct ComposePortRow {
        #[template_child]
        pub(super) host_port_entry: gtk::TemplateChild<gtk::Entry>,
        #[template_child]
        pub(super) container_port_entry: gtk::TemplateChild<gtk::Entry>,
        #[template_child]
        pub(super) remove_button: gtk::TemplateChild<gtk::Button>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for ComposePortRow {
        const NAME: &'static str = "StacksComposePortRow";
        type Type = super::ComposePortRow;
        type ParentType = gtk::ListBoxRow;

        fn class_init(klass: &mut Self::Class) {
            klass.bind_template();
        }

        fn instance_init(obj: &glib::subclass::InitializingObject<Self>) {
            obj.init_template();
        }
    }

    impl ObjectImpl for ComposePortRow {}
    impl WidgetImpl for ComposePortRow {}
    impl ListBoxRowImpl for ComposePortRow {}
}

glib::wrapper! {
    pub(crate) struct ComposePortRow(ObjectSubclass<imp::ComposePortRow>)
        @extends gtk::ListBoxRow, gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget, gtk::Actionable;
}

impl ComposePortRow {
    pub fn new() -> Self {
        glib::Object::new()
    }

    /// Create a row for a port in short notation.
    pub fn with_spec(spec: &str) -> Self {
        let row = Self::new();
        let (host, container) = form::split_port(spec);
        row.imp().host_port_entry.set_text(host);
        row.imp().container_port_entry.set_text(container);
        row
    }

    /// Get the port in short notation. It is empty if nothing was entered.
    pub fn to_spec(&self) -> String {
        form::join_port(
            self.imp().host_port_entry.text().trim(),
            self.imp().container_port_entry.text().trim(),
        )
    }

    /// Only allow to remove the port, but not to change it.
    pub fn set_read_only(&self, tooltip: &str) {
        for entry in [
            &*self.imp().host_port_entry,
            &*self.imp().container_port_entry,
        ] {
            entry.set_sensitive(false);
        }
        self.set_tooltip_text(Some(tooltip));
    }

    pub fn remove_button(&self) -> gtk::Button {
        self.imp().remove_button.get()
    }
}
