//! Opens the stack pages. Mistakes in their templates and bindings only show up at runtime.

use std::path::Path;

use gettextrs::gettext;
use gtk::gio;
use gtk::glib;
use gtk::prelude::*;

use crate::compose::discovery;
use crate::config;
use crate::model;
use crate::view;

fn stack(fixture: &str) -> model::Stack {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(fixture);
    model::Stack::from_dto(&discovery::scan_stack(&path).unwrap())
}

/// Everything is in one test because GTK can only be used from the thread that initialized it.
#[test]
fn test_stack_pages_open() {
    // The automatic checks have to open the pages, so nothing may be skipped there.
    let is_ci = std::env::var_os("CI").is_some();

    if adw::init().is_err() {
        assert!(!is_ci, "no display available");
        eprintln!("Skipped: no display available");
        return;
    }
    crate::init();

    // Some rows are shared with other pages, whose templates come from the installed resources.
    let has_resources = gio::Resource::load(config::UI_RESOURCES_FILE)
        .map(|resource| gio::resources_register(&resource))
        .is_ok();
    if !has_resources {
        assert!(!is_ci, "the resources aren't installed");
        eprintln!("The service editor is skipped: the resources aren't installed");
    }

    for fixture in ["flat_stack", "modular_stack", "nested_stack"] {
        let stack = stack(fixture);

        view::StackRow::new().set_stack(Some(&stack));
        view::StackDetailsPage::new().set_stack(Some(&stack));
        view::StackEditorPage::new().set_stack(Some(&stack));

        let service = stack
            .service_list()
            .item(0)
            .and_downcast::<model::ComposeService>()
            .unwrap();
        assert_eq!(service.status_label(), gettext("Not created"));
        view::StackNetworkPage::new(&stack, None);
        if let Some(network) = stack
            .network_list()
            .item(0)
            .and_downcast::<model::DockerNetwork>()
        {
            view::NetworkRow::editable(&network);
            view::StackNetworkPage::new(&stack, Some(&network.name()));
        }
        if has_resources {
            view::ComposeServiceEditorPage::new(&stack, None);
            view::ComposeServiceEditorPage::new(&stack, Some(&service.name()));
        }
    }

    for path in [None, Some("/nonexistent")] {
        let client: Option<&model::Client> = None;
        let stack_list: model::StackList =
            glib::Object::builder().property("client", client).build();
        let manager: model::StackManager = glib::Object::builder()
            .property("stack-list", stack_list)
            .property("root-path", path)
            .build();
        view::StackCreationPage::new(&manager);
    }

    view::PlanReviewPage::new().set_diff(Some("+added".to_owned()));
    view::ComposeExtraFieldRow::new();
    view::ComposePortRow::new();
    view::ComposeVolumeRow::new();
}
