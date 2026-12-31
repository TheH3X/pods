use gettextrs::gettext;
use gtk::glib;
use gtk::glib::Properties;
use gtk::glib::subclass::prelude::*;
use gtk::prelude::*;
use gtk::subclass::prelude::*;

mod imp {
    use super::*;

    #[derive(Debug, Default, Properties, gtk::CompositeTemplate)]
    #[properties(wrapper_type = super::StackRow)]
    #[template(string = r#"
    <interface>
      <template class="StacksStackRow" parent="GtkListBoxRow">
        <child>
          <object class="GtkBox">
            <property name="orientation">horizontal</property>
            <property name="spacing">12</property>
            <property name="margin-top">12</property>
            <property name="margin-bottom">12</property>
            <property name="margin-start">12</property>
            <property name="margin-end">12</property>

            <!-- Stack icon -->
            <child>
              <object class="GtkImage" id="stack_icon">
                <property name="icon-name">view-grid-symbolic</property>
                <property name="pixel-size">24</property>
                <property name="valign">center</property>
              </object>
            </child>

            <!-- Name + service count -->
            <child>
              <object class="GtkBox">
                <property name="orientation">vertical</property>
                <property name="hexpand">true</property>
                <property name="spacing">2</property>
                <property name="valign">center</property>
                <child>
                  <object class="GtkLabel" id="name_label">
                    <property name="halign">start</property>
                    <property name="css-classes">heading</property>
                    <property name="ellipsize">end</property>
                  </object>
                </child>
                <child>
                  <object class="GtkLabel" id="subtitle_label">
                    <property name="halign">start</property>
                    <property name="css-classes">dim-label&#10;caption</property>
                    <property name="ellipsize">end</property>
                  </object>
                </child>
              </object>
            </child>

            <!-- Status badges -->
            <child>
              <object class="GtkBox" id="status_box">
                <property name="orientation">horizontal</property>
                <property name="spacing">4</property>
                <property name="valign">center</property>
                <child>
                  <object class="GtkLabel" id="running_badge">
                    <property name="css-classes">status-badge-small&#10;container-status-running</property>
                    <property name="visible">false</property>
                  </object>
                </child>
                <child>
                  <object class="GtkLabel" id="stopped_badge">
                    <property name="css-classes">status-badge-small&#10;container-status-not-running</property>
                    <property name="visible">false</property>
                  </object>
                </child>
                <child>
                  <object class="GtkLabel" id="error_badge">
                    <property name="css-classes">status-badge-small&#10;container-status-dead</property>
                    <property name="visible">false</property>
                  </object>
                </child>
              </object>
            </child>

            <!-- Navigate arrow -->
            <child>
              <object class="GtkImage">
                <property name="icon-name">go-next-symbolic</property>
                <property name="valign">center</property>
                <property name="css-classes">dim-label</property>
              </object>
            </child>
          </object>
        </child>
      </template>
    </interface>
    "#)]
    pub(crate) struct StackRow {
        #[template_child]
        pub(super) name_label: gtk::TemplateChild<gtk::Label>,
        #[template_child]
        pub(super) subtitle_label: gtk::TemplateChild<gtk::Label>,
        #[template_child]
        pub(super) running_badge: gtk::TemplateChild<gtk::Label>,
        #[template_child]
        pub(super) stopped_badge: gtk::TemplateChild<gtk::Label>,
        #[template_child]
        pub(super) error_badge: gtk::TemplateChild<gtk::Label>,
        #[property(get, set = Self::set_stack, nullable)]
        pub(super) stack: glib::WeakRef<crate::model::Stack>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for StackRow {
        const NAME: &'static str = "StacksStackRow";
        type Type = super::StackRow;
        type ParentType = gtk::ListBoxRow;

        fn class_init(klass: &mut Self::Class) {
            klass.bind_template();
        }

        fn instance_init(obj: &glib::subclass::InitializingObject<Self>) {
            obj.init_template();
        }
    }

    impl ObjectImpl for StackRow {
        fn properties() -> &'static [glib::ParamSpec] {
            Self::derived_properties()
        }

        fn set_property(&self, id: usize, value: &glib::Value, pspec: &glib::ParamSpec) {
            self.derived_set_property(id, value, pspec);
        }

        fn property(&self, id: usize, pspec: &glib::ParamSpec) -> glib::Value {
            self.derived_property(id, pspec)
        }
    }

    impl WidgetImpl for StackRow {}
    impl ListBoxRowImpl for StackRow {}

    impl StackRow {
        fn set_stack(&self, value: Option<&crate::model::Stack>) {
            if self.obj().stack().as_ref() == value {
                return;
            }

            if let Some(stack) = value {
                // Bind name
                stack
                    .bind_property("name", &*self.name_label, "label")
                    .sync_create()
                    .build();

                self.update_subtitle(stack);
                stack.connect_layout_type_notify(glib::clone!(
                    #[weak(rename_to = row)]
                    self,
                    move |stack| row.update_subtitle(stack)
                ));

                // Status badges
                for (property, badge) in [
                    ("running-count", &self.running_badge),
                    ("stopped-count", &self.stopped_badge),
                    ("error-count", &self.error_badge),
                ] {
                    stack
                        .bind_property(property, &**badge, "label")
                        .transform_to(|_, count: u32| Some(count.to_string()))
                        .sync_create()
                        .build();
                    stack
                        .bind_property(property, &**badge, "visible")
                        .transform_to(|_, count: u32| Some(count > 0))
                        .sync_create()
                        .build();
                }
            }

            self.stack.set(value);
        }

        fn update_subtitle(&self, stack: &crate::model::Stack) {
            let error = stack.error();
            self.obj().set_tooltip_text(error.as_deref());

            if error.is_some() {
                self.subtitle_label
                    .set_label(&gettext("Some compose files have problems"));
                self.subtitle_label.set_css_classes(&["error", "caption"]);
                return;
            }

            // Build subtitle from service count and layout
            let service_count = stack.service_count();
            self.subtitle_label.set_label(&format!(
                "{} service{} · {} layout",
                service_count,
                if service_count == 1 { "" } else { "s" },
                stack.layout_type().unwrap_or_default(),
            ));
        }
    }
}

glib::wrapper! {
    pub(crate) struct StackRow(ObjectSubclass<imp::StackRow>)
        @extends gtk::ListBoxRow, gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget, gtk::Actionable;
}

impl StackRow {
    #[allow(dead_code)]
    pub fn new() -> Self {
        glib::Object::new()
    }
}
