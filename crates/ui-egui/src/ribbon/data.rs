use super::controls::{act, control_keytip, keytip, menu_items, popup_command, sep};
use super::{Icon, SheetApp, Ui, big_button, big_split_button, json, keytip_table, small_button};

pub(super) fn data(app: &mut SheetApp, ui: &mut Ui) {
    let lang = app.ui.language;
    // The button opens a text or CSV file; its menu can also import the text on the clipboard.
    let (gd, gd_menu) = big_split_button(ui, Icon::Folder, lang.tr("Get Data\n(Text/CSV)"), lang.tr("Import a text or CSV file"));
    // Alt, A, P, N opens the menu with its item letters, G for a file and C for the clipboard,
    // which the button's own badge would repeat.
    let keyed = keytip_table::opens_menu(app.keytips.prefix().unwrap_or_default(), "data.getData");
    if !keyed {
        control_keytip(app, ui, &gd_menu, "data.getData");
    }
    if gd.clicked() {
        app.open_dialog("open", json!({}));
    }
    egui::Popup::menu(&gd_menu).open_memory(popup_command(keyed, gd_menu.clicked())).show(|ui| {
        menu_items(app, ui, &[("From Text/CSV…", "data.getData", json!({})), ("From Clipboard…", "dialog:fromClipboard", json!({}))]);
    });
    sep(ui);
    ui.vertical(|ui| {
        let __k = small_button(ui, Icon::SortAsc, "", lang.tr("Sort A to Z"), false);
        control_keytip(app, ui, &__k, "data.sortAscending");
        if __k.clicked() {
            act(app, "data.sortAscending", json!({}));
        }
        let __k = small_button(ui, Icon::SortDesc, "", lang.tr("Sort Z to A"), false);
        control_keytip(app, ui, &__k, "data.sortDescending");
        if __k.clicked() {
            act(app, "data.sortDescending", json!({}));
        }
    });
    let __k = big_button(ui, Icon::SortFilter, lang.tr("Sort"), lang.tr("Custom Sort"), false);
    control_keytip(app, ui, &__k, "dialog:sort");
    if __k.clicked() {
        app.open_dialog("sort", json!({}));
    }
    let __k = big_button(ui, Icon::Filter, lang.tr("Filter"), lang.tr("Filter"), false);
    control_keytip(app, ui, &__k, "data.filter");
    if __k.clicked() {
        act(app, "data.filter", json!({}));
    }
    ui.vertical(|ui| {
        let __k = small_button(ui, Icon::Eraser, lang.tr("Clear"), lang.tr("Clear Filter"), false);
        control_keytip(app, ui, &__k, "data.clearFilter");
        if __k.clicked() {
            act(app, "data.clearFilter", json!({}));
        }
        let __k = small_button(ui, Icon::Redo, lang.tr("Reapply"), lang.tr("Reapply"), false);
        control_keytip(app, ui, &__k, "data.reapply");
        if __k.clicked() {
            act(app, "data.reapply", json!({}));
        }
        let __k = small_button(ui, Icon::Filter, lang.tr("Advanced"), lang.tr("Advanced Filter"), false);
        control_keytip(app, ui, &__k, "dialog:advancedFilter");
        if __k.clicked() {
            app.open_dialog("advancedFilter", json!({}));
        }
    });
    sep(ui);
    let __k = big_button(ui, Icon::TextColumns, lang.tr("Text to\nColumns"), lang.tr("Text to Columns"), false);
    control_keytip(app, ui, &__k, "dialog:textToColumns");
    if __k.clicked() {
        app.open_dialog("textToColumns", json!({}));
    }
    let __k = big_button(ui, Icon::FillDown, lang.tr("Flash\nFill"), lang.tr("Flash Fill"), false);
    control_keytip(app, ui, &__k, "edit.flashFill");
    if __k.clicked() {
        act(app, "edit.flashFill", json!({}));
    }
    let __k = big_button(ui, Icon::Duplicates, lang.tr("Remove\nDuplicates"), lang.tr("Remove Duplicates"), false);
    control_keytip(app, ui, &__k, "dialog:removeDuplicates");
    if __k.clicked() {
        app.open_dialog("removeDuplicates", json!({}));
    }
    let dv = big_button(ui, Icon::Validation, lang.tr("Data\nValidation"), lang.tr("Data Validation"), true);
    for sequence in keytip_table::group_extension(app.keytips.prefix().unwrap_or_default(), &["data.validation", "data.circleInvalid"]) {
        keytip(app, ui, sequence, dv.rect.center_bottom());
    }
    egui::Popup::menu(&dv).show(|ui| {
        menu_items(
            app,
            ui,
            &[
                ("Data Validation…", "dialog:dataValidation", json!({})),
                ("Circle Invalid Data", "data.circleInvalid", json!({})),
                ("Clear Validation", "data.validation", json!({"clear": true})),
            ],
        );
    });
    sep(ui);
    let wi = big_button(ui, Icon::Calc, lang.tr("What-If\nAnalysis"), lang.tr("What-If Analysis"), true);
    for sequence in
        keytip_table::group_extension(app.keytips.prefix().unwrap_or_default(), &["dialog:goalSeek", "data.scenarioManager", "data.dataTable"])
    {
        keytip(app, ui, sequence, wi.rect.center_bottom());
    }
    egui::Popup::menu(&wi).show(|ui| {
        menu_items(
            app,
            ui,
            &[
                ("Goal Seek…", "dialog:goalSeek", json!({})),
                ("Scenario Manager…", "data.scenarioManager", json!({})),
                ("Data Table…", "data.dataTable", json!({})),
            ],
        );
    });
    if big_button(ui, Icon::ChartLine, lang.tr("Forecast\nSheet"), lang.tr("Forecast Sheet"), false).clicked() {
        app.open_dialog("forecastSheet", json!({}));
    }
    sep(ui);
    ui.vertical(|ui| {
        let __k = small_button(ui, Icon::Group, lang.tr("Group"), lang.tr("Group"), false);
        control_keytip(app, ui, &__k, "data.group");
        if __k.clicked() {
            act(app, "data.group", json!({}));
        }
        let __k = small_button(ui, Icon::Ungroup, lang.tr("Ungroup"), lang.tr("Ungroup"), false);
        control_keytip(app, ui, &__k, "data.ungroup");
        if __k.clicked() {
            act(app, "data.ungroup", json!({}));
        }
        let __k = small_button(ui, Icon::Subtotal, lang.tr("Subtotal"), lang.tr("Subtotal"), false);
        control_keytip(app, ui, &__k, "dialog:subtotal");
        if __k.clicked() {
            app.open_dialog("subtotal", json!({}));
        }
    });
    ui.vertical(|ui| {
        if small_button(ui, Icon::Plus, lang.tr("Show Detail"), lang.tr("Show Detail"), false).clicked() {
            act(app, "data.showDetail", json!({}));
        }
        if small_button(ui, Icon::Minus, lang.tr("Hide Detail"), lang.tr("Hide Detail"), false).clicked() {
            act(app, "data.hideDetail", json!({}));
        }
        if small_button(ui, Icon::Settings, lang.tr("Settings"), lang.tr("Outline Settings"), false).clicked() {
            app.open_dialog("outlineSettings", json!({}));
        }
    });
    sep(ui);
    if big_button(ui, Icon::ChartBar, lang.tr("Data\nAnalysis"), lang.tr("Data Analysis"), false).clicked() {
        app.open_dialog("analysisToolPak", json!({}));
    }
    sep(ui);
    if big_button(ui, Icon::Function, lang.tr("Solver"), lang.tr("Solver"), false).clicked() {
        app.open_dialog("solver", json!({}));
    }
}
