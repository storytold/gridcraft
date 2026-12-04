use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::Duration;

use serde_json::{Value, json};

/// A paper offered by a system printer. Dimensions are in points.
#[derive(Clone, Debug, PartialEq)]
pub struct Paper {
    pub id: String,
    pub name: String,
    pub width: f64,
    pub height: f64,
    /// The exact CUPS choice, where the spooler takes one independently of the PDF geometry.
    pub cups_media: Option<String>,
    /// The exact form that the selected Windows driver offered.
    pub windows_form: Option<craft_print::WindowsPaperForm>,
}

impl Paper {
    pub(crate) fn apply(&self, params: &mut Value) {
        if !params.is_object() {
            *params = json!({});
        }
        if let Some(fields) = params.as_object_mut() {
            fields.insert("paperOverride".into(), json!({"name":self.name,"width":self.width,"height":self.height}));
        }
    }

    fn usable(&self) -> bool {
        !self.name.trim().is_empty() && [self.width, self.height].iter().all(|side| (36.0..=14_400.0).contains(side))
    }
}

pub type DiscoverPapers = Box<dyn Fn(&str) -> Receiver<Vec<Paper>>>;

/// Paper choices belong to the selected queue and window, never the workbook.
#[derive(Default)]
pub(crate) struct PaperSelection {
    queue: String,
    offered: Option<Vec<Paper>>,
    pub(super) selected: Option<String>,
    pending: Vec<(String, Receiver<Vec<Paper>>)>,
}

impl PaperSelection {
    pub(super) fn set_queue(&mut self, queue: &str) {
        if self.queue != queue {
            self.queue = queue.into();
            self.offered = None;
            self.selected = None;
        }
    }

    pub(crate) fn poll(&mut self, queue: &str, discover: &DiscoverPapers, ctx: &egui::Context) {
        self.set_queue(queue);
        self.pending.retain(|(requested, answer)| {
            match answer.try_recv() {
                Err(TryRecvError::Empty) => return true,
                Ok(mut papers) if *requested == self.queue => {
                    papers.retain(Paper::usable);
                    self.offered = Some(papers);
                }
                Err(TryRecvError::Disconnected) if *requested == self.queue => self.offered = Some(Vec::new()),
                _ => {}
            }
            false
        });
        if !queue.is_empty() && self.offered.is_none() && self.pending.len() < 2 && !self.pending.iter().any(|(requested, _)| requested == queue) {
            self.pending.push((queue.into(), discover(queue)));
        }
        if !self.pending.is_empty() {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
    }

    pub(super) fn offered(&self, queue: &str) -> &[Paper] {
        if self.queue == queue { self.offered.as_deref().unwrap_or_default() } else { &[] }
    }

    pub(super) fn loading(&self, queue: &str) -> bool {
        !queue.is_empty() && (self.queue != queue || self.offered.is_none())
    }

    pub(crate) fn selected(&self, queue: &str) -> Option<&Paper> {
        self.offered(queue).iter().find(|paper| self.selected.as_deref() == Some(paper.id.as_str()))
    }

    pub(crate) fn show(&mut self, ui: &mut egui::Ui, queue: &str, language: crate::i18n::Language, enabled: bool) {
        use egui::accesskit::Role;
        let papers = self.offered(queue);
        let default = language.tr("Use workbook paper");
        let label = language.tr("Paper");
        let value = self.selected(queue).map_or(default, |paper| paper.name.as_str());
        let mut selected = self.selected.clone();
        ui.horizontal(|ui| {
            ui.label(label);
            ui.add_enabled_ui(enabled && !papers.is_empty(), |ui| {
                let response = egui::ComboBox::from_id_salt("gridcraft_queue_paper")
                    .width(200.0)
                    .selected_text(value)
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut selected, None, default);
                        for paper in papers {
                            ui.selectable_value(&mut selected, Some(paper.id.clone()), &paper.name);
                        }
                    })
                    .response;
                ui.ctx().accesskit_node_builder(response.id, |node| node.set_label(label));
            });
        });
        self.selected = selected;
        if self.loading(queue) {
            let response = ui.label(language.tr("Looking for printer paper sizes…"));
            response.ctx.accesskit_node_builder(response.id, |node| node.set_role(Role::Status));
        }
    }
}
