//! What would be lost if the app went away now.

use super::SheetApp;
use crate::{editor, macro_editor, paper_view, text_box};

impl SheetApp {
    /// Whether closing the app without asking would lose something: a workbook with unsaved
    /// changes, or a changed entry that is still being typed.
    pub fn has_unsaved_work(&self) -> bool {
        self.session.documents().iter().any(|d| d.is_dirty()) || self.has_changed_draft()
    }

    /// Whether an open editor (cell, text box, header or footer, macro steps) holds a change its
    /// workbook doesn't have. Other fields change nothing until they are confirmed.
    fn has_changed_draft(&self) -> bool {
        self.open_drafts().any(|drafts| {
            drafts.cell.is_some_and(|ed| self.cell_draft_is_changed(ed))
                || drafts.text_box.is_some_and(text_box::EditState::is_changed)
                || drafts.header_footer.is_some_and(paper_view::HfEdit::is_changed)
        }) || self.macros.editor.as_ref().is_some_and(macro_editor::Editor::has_unsaved_changes)
    }

    fn cell_draft_is_changed(&self, ed: &editor::EditState) -> bool {
        self.session.documents().iter().find(|d| d.uid == ed.doc).is_some_and(|d| ed.would_change_cell(&d.wb))
    }
}
