use adw::subclass::prelude::*;
use gtk::glib;
use gtk::glib::Properties;
use gtk::prelude::*;
use sourceview5::prelude::*;

mod imp {
    use super::*;

    #[derive(Debug, Default, Properties, gtk::CompositeTemplate)]
    #[properties(wrapper_type = super::PlanReviewPage)]
    #[template(string = r#"
    <interface>
      <template class="StacksPlanReviewPage" parent="AdwNavigationPage">
        <child>
          <object class="GtkBox">
            <property name="orientation">vertical</property>
            <child>
              <object class="AdwHeaderBar">
                <child type="end">
                  <object class="GtkButton" id="save_button">
                    <property name="label">Save</property>
                    <property name="css-classes">suggested-action</property>
                  </object>
                </child>
              </object>
            </child>
            <child>
              <object class="GtkScrolledWindow">
                <property name="vexpand">true</property>
                <child>
                  <object class="GtkSourceView" id="source_view">
                    <property name="editable">false</property>
                    <property name="monospace">true</property>
                    <property name="show-line-numbers">true</property>
                  </object>
                </child>
              </object>
            </child>
          </object>
        </child>
      </template>
    </interface>
    "#)]
    pub(crate) struct PlanReviewPage {
        #[template_child]
        pub(super) source_view: gtk::TemplateChild<sourceview5::View>,
        #[template_child]
        pub(super) save_button: gtk::TemplateChild<gtk::Button>,
        #[property(get, set = Self::set_diff, nullable)]
        pub(super) diff: std::cell::RefCell<Option<String>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for PlanReviewPage {
        const NAME: &'static str = "StacksPlanReviewPage";
        type Type = super::PlanReviewPage;
        type ParentType = adw::NavigationPage;

        fn class_init(klass: &mut Self::Class) {
            klass.bind_template();
        }

        fn instance_init(obj: &glib::subclass::InitializingObject<Self>) {
            obj.init_template();
        }
    }

    impl ObjectImpl for PlanReviewPage {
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

    impl WidgetImpl for PlanReviewPage {}
    impl adw::subclass::navigation_page::NavigationPageImpl for PlanReviewPage {}

    impl PlanReviewPage {
        fn set_diff(&self, value: Option<String>) {
            if let Some(ref text) = value {
                let buffer = sourceview5::Buffer::new(None);

                // Set language to diff
                let manager = sourceview5::LanguageManager::default();
                if true {
                    if let Some(lang) = manager.language("diff") {
                        buffer.set_language(Some(&lang));
                    }
                }

                buffer.set_text(text);
                self.source_view.set_buffer(Some(&buffer));
            }
            self.diff.replace(value);
        }
    }
}

glib::wrapper! {
    pub(crate) struct PlanReviewPage(ObjectSubclass<imp::PlanReviewPage>)
        @extends adw::NavigationPage, gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl PlanReviewPage {
    pub fn new() -> Self {
        glib::Object::new()
    }

    pub fn save_button(&self) -> gtk::Button {
        self.imp().save_button.get()
    }
}
