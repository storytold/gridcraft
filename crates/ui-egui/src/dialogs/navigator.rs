//! A file picker supplies the path, or the user approves a saved query in the
//! queries pane. Neither path can be supplied by ui.dialog or ui.dialog.set.
use super::{Dialog, Json, SheetApp, json};
use crate::i18n::Language;
use egui::Ui;

impl Dialog {
    pub(crate) fn data_source(path:String, choices:Vec<Json>, query:String, parquet:bool) -> Self {
        Self::form("workbookSource","Navigator","data.getData",vec![],json!({
            "path":path,"choices":choices,"choice":0,"queryName":query,"parquet":parquet,
            "steps":[],"linked":true,"destination":"new"
        }))
    }

    pub(crate) fn edit_query(query:&Json) -> Self {
        let mut d=Self::form("workbookSource","Transform Data","data.getData",vec![],json!({
            "path":query["path"],"source":query,"refreshQuery":query["name"],"steps":query["steps"]
        }));
        d.tab="transform".into();
        d
    }
}

fn text<'a>(d:&'a Dialog,key:&str)->&'a str{
    d.values.get(key).and_then(Json::as_str).unwrap_or_default()
}

fn steps(d:&Dialog)->&[Json] {
    d.values.get("steps").and_then(Json::as_array).map(Vec::as_slice).unwrap_or_default()
}

fn source(d:&Dialog)->Json{
    let mut p=json!({"path":text(d,"path"),"steps":steps(d)});
    if let Some(saved)=d.values.get("source") {
        for key in ["sourceSheet","sourceTable","sourceColumns","sourceRange","delimiter"] {
            if !saved[key].is_null(){p[key]=saved[key].clone();}
        }
        return p;
    }
    let index=d.values.get("choice").and_then(Json::as_u64).unwrap_or_default() as usize;
    if let Some(choice)=d.values.get("choices").and_then(|v|v.get(index)){
        p["sourceSheet"]=choice["sourceSheet"].clone();
        if choice["sourceTable"].is_string(){
            p["sourceTable"]=choice["sourceTable"].clone();
        } else if !text(d,"sourceRange").trim().is_empty(){
            p["sourceRange"]=json!(text(d,"sourceRange").trim());
        }
    }
    if d.values.get("parquet")==Some(&Json::Bool(true)) && !text(d,"fields").trim().is_empty(){
        p["sourceColumns"]=json!(text(d,"fields").split(',').map(str::trim).collect::<Vec<_>>());
    }
    p
}

pub(super) fn params(d:&Dialog)->Json{
    if let Some(name)=d.values.get("refreshQuery") {
        return json!({"path":text(d,"path"),"refreshQuery":name,"steps":steps(d)});
    }
    let mut p=source(d);
    let destination=text(d,"destination");
    if destination=="connection" {
        p["connectionOnly"]=json!(true);
    } else if destination=="existing" || !text(d,"at").trim().is_empty(){
        p["at"]=json!(text(d,"at").trim());
    } else if !text(d,"replaceRange").trim().is_empty(){
        p["replaceRange"]=json!(text(d,"replaceRange").trim());
    }
    if destination=="connection" || (destination!="replace" && d.values.get("linked")==Some(&Json::Bool(true)) && p["replaceRange"].is_null()) {
        p["queryName"]=json!(text(d,"queryName").trim());
    }
    p
}

fn input(ui:&mut Ui,d:&mut Dialog,key:&str,label:&str,width:f32){
    ui.horizontal(|ui|{
        let label=ui.label(label);
        let mut val=text(d,key).to_owned();
        let response=ui.add(egui::TextEdit::singleline(&mut val).desired_width(width)).labelled_by(label.id);
        if response.changed(){d.set_value(key,json!(val));}
    });
}

fn select(ui:&mut Ui,d:&mut Dialog,key:&str,label:&str,opts:&[(&str,&str)]) {
    let mut current=text(d,key).to_string();
    if !opts.iter().any(|(v,_)| *v==current) {
        current=opts.first().map(|(key,_)|*key).unwrap_or_default().to_string();
    }
    let mut picked=current.as_str();
    let shown=opts.iter().find(|(v,_)|*v==picked).map(|(_,s)|*s).unwrap_or_default();
    ui.horizontal(|ui|{
        let prompt=ui.label(label);
        egui::ComboBox::from_id_salt(key).selected_text(shown).width(145.0).show_ui(ui,|ui|{
            for (v,s) in opts {ui.selectable_value(&mut picked,*v,*s);}
        }).response.labelled_by(prompt.id);
    });
    if text(d,key)!=picked {d.set_value(key,json!(picked));}
}

fn sheet_list(ui:&mut Ui,d:&mut Dialog,lang:Language,height:f32) {
    let selected=d.values.get("choice").and_then(Json::as_u64).unwrap_or_default() as usize;
    let choices=d.values.get("choices").and_then(Json::as_array).map(Vec::as_slice).unwrap_or_default();
    let table=choices.get(selected).is_some_and(|c|c["sourceTable"].is_string());
    if choices.is_empty(){
        if d.values.get("parquet")==Some(&Json::Bool(true)){
            input(ui,d,"fields",lang.tr("Columns"),220.0);
            ui.small(lang.tr("Comma-separated field names. Leave blank for all columns."));
        }
        return;
    }
    let mut pick=selected;
    ui.horizontal(|ui|{
        ui.strong(lang.tr("Sheets and tables"));
        let prompt=ui.label(lang.tr("Search"));
        let search=ui.add(egui::TextEdit::singleline(&mut d.search).desired_width(160.0)).labelled_by(prompt.id);
        super::show::take_first_focus(d,&search);
    });
    let needle=d.search.to_lowercase();
    egui::ScrollArea::vertical().id_salt("objects").max_height(height).show(ui,|ui|{
        for (i,c) in d.values.get("choices").and_then(Json::as_array).into_iter().flatten().enumerate(){
            let label=c["label"].as_str().unwrap_or_default();
            if label.to_lowercase().contains(&needle) {
                ui.selectable_value(&mut pick,i,label);
            }
        }
    });
    if pick!=selected{
        d.set_value("choice",json!(pick));
        d.values.remove("sourceRange");
    } else if !table {
        input(ui,d,"sourceRange",lang.tr("Optional range"),100.0);
    }
}

fn preview(app:&mut SheetApp,ui:&mut Ui,d:&mut Dialog,height:f32)->bool{
    let lang=app.ui.language;
    let mut p=source(d);
    p["preview"]=json!(true);
    let stale=d.result.as_ref().is_none_or(|r|r["request"]!=p);
    let refresh=ui.horizontal(|ui|{
        ui.strong(lang.tr("Data preview"));
        ui.button(lang.tr("Refresh Preview")).clicked()
    }).inner;
    // Avoid reading a large file for every keystroke in a range or field list.
    if refresh || (stale && !ui.ctx().wants_keyboard_input()) || d.result.is_none() {
        let data=app.run("data.getData",p.clone()).unwrap_or_else(|e|json!({"error":e}));
        d.result=Some(json!({"request":p,"data":data}));
    }
    let Some(result)=d.result.as_ref() else{return false};
    if result["request"]!=p {ui.label(lang.tr("Refresh the preview to apply your changes."));return false;}
    let data=&result["data"];
    if let Some(e)=data["error"].as_str(){ui.label(e);return false;}
    let Some(rows)=data["values"].as_array() else{ui.label(lang.tr("No preview available."));return false;};
    ui.horizontal_wrapped(|ui|{
        ui.label(format!("{} {}  ·  {} {}",data["rows"],lang.tr("rows"),data["cols"],lang.tr("columns")));
        if data["truncated"]==true {ui.small(lang.tr("Preview shows a sample."));}
    });
    egui::Frame::group(ui.style()).show(ui,|ui|{
        egui::ScrollArea::both().id_salt("preview").auto_shrink([false,false]).max_height(height).show(ui,|ui|{
            egui::Grid::new("sample").striped(true).min_col_width(72.0).max_col_width(165.0).show(ui,|ui|{
                for (i,row) in rows.iter().enumerate(){
                    for cell in row.as_array().into_iter().flatten(){
                        let value=cell.as_str().unwrap_or_default();
                        let label=if i==0 {egui::RichText::new(value).strong()}else{egui::RichText::new(value)};
                        ui.add(egui::Label::new(label).truncate()).on_hover_text(value);
                    }
                    ui.end_row();
                }
            });
        });
    });
    for note in data["warnings"].as_array().into_iter().flatten().filter_map(Json::as_str) {ui.small(note);}
    true
}
