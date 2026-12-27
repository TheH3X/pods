//! Opens the stack pages. Mistakes in their templates and bindings only show up at runtime.

use std::path::Path;

use gettextrs::gettext;
use gtk::prelude::*;

use crate::compose::discovery;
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
    if adw::init().is_err() {
        eprintln!("Skipped: no display available");
        return;
    }
    crate::init();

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
        view::ComposeServiceEditorPage::new().set_service(Some(&service));
    }

    view::PlanReviewPage::new().set_diff(Some("+added".to_owned()));
    view::ComposeEnvRow::new();
    view::ComposeExtraFieldRow::new();
    view::ComposePortRow::new();
    view::ComposeVolumeRow::new();
}
