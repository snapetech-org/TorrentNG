//! Single-field edits. The server must advertise support and the affected
//! metadata must still agree with what the user reviewed.
use crate::model::TorrentDetail;
use eframe::egui;
use serde_json::{json, Value};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Operation {
    Rename,
    Category,
    AddTag,
    DropTag,
    Move,
    AddTracker,
    ChangeTracker,
    DropTracker,
}
use Operation::*;
impl Operation {
    fn label(self) -> &'static str {
        match self {
            Rename => "Rename in library",
            Category => "Change category",
            AddTag => "Add tag",
            DropTag => "Remove tag",
            Move => "Move data",
            AddTracker => "Add tracker",
            ChangeTracker => "Replace tracker",
            DropTracker => "Remove tracker",
        }
    }
    fn flag(self) -> &'static str {
        match self {
            Rename => "supports_torrent_rename",
            Category => "supports_categories",
            AddTag | DropTag => "supports_tags",
            Move => "supports_location_update",
            _ => "supports_tracker_edit",
        }
    }
    pub fn tracker(self) -> bool {
        matches!(self, AddTracker | ChangeTracker | DropTracker)
    }
}

pub fn endpoint(url: &str) -> String {
    reqwest::Url::parse(url)
        .ok()
        .and_then(|u| {
            let host = u.host_str()?;
            Some(format!(
                "{}://{}{}",
                u.scheme(),
                host,
                u.port().map(|p| format!(":{p}")).unwrap_or_default()
            ))
        })
        .unwrap_or_else(|| "Unknown tracker".into())
}

#[derive(Clone)]
pub struct Editor {
    pub hash: String,
    added: i64,
    name: String,
    category: String,
    tags: Vec<String>,
    path: String,
    private: bool,
    trackers: Vec<String>,
    flags: Value,
    pub op: Operation,
    pub value: String,
    pub index: usize,
    confirmed: bool,
}
impl std::fmt::Debug for Editor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Editor")
            .field("op", &self.op)
            .finish_non_exhaustive()
    }
}

impl Editor {
    pub fn new(detail: TorrentDetail, flags: Value) -> Self {
        let s = detail.summary;
        Self {
            hash: s.info_hash,
            added: s.added_at,
            name: s.name.clone(),
            category: s.category.unwrap_or_default(),
            tags: s.tags,
            path: s.save_path,
            private: detail.is_private,
            trackers: detail.trackers,
            flags,
            op: Rename,
            value: s.name,
            index: 0,
            confirmed: false,
        }
    }
    pub fn supported(&self, op: Operation) -> bool {
        self.flags[op.flag()] == true
    }
    fn check(&self) -> Result<(), &'static str> {
        if !self.supported(self.op) {
            return Err("The connected server has not advertised this operation.");
        }
        let value = self.value.trim();
        if value.is_empty() && !matches!(self.op, Category | DropTag | DropTracker) {
            return Err("Enter a value.");
        }
        if value.chars().any(char::is_control) {
            return Err("Remove control characters.");
        }
        if self.op == DropTag && self.index >= self.tags.len() {
            return Err("No tag selected.");
        }
        if matches!(self.op, ChangeTracker | DropTracker) && self.index >= self.trackers.len() {
            return Err("No tracker selected.");
        }
        if self.private && self.op == DropTracker && self.trackers.len() <= 1 {
            return Err("Replace the last private tracker instead.");
        }
        if matches!(self.op, AddTracker | ChangeTracker) {
            let u = reqwest::Url::parse(value).map_err(|_| "Enter a tracker URL.")?;
            if !matches!(u.scheme(), "http" | "https" | "udp")
                || u.host_str().is_none()
                || u.fragment().is_some()
            {
                return Err("Use an HTTP, HTTPS or UDP tracker with a host and no fragment.");
            }
            if self.trackers.iter().any(|t| t == value) {
                return Err("Tracker already present.");
            }
        }
        match self.op {
            Rename if value == self.name => Err("Enter a new display name."),
            Move if value == self.path => Err("Choose a different server folder."),
            Category if value == self.category => Err("Choose a different category."),
            AddTag if self.tags.iter().any(|t| t == value) => Err("Tag already present."),
            _ => Ok(()),
        }
    }
    pub(crate) fn request(
        &self,
        now: &TorrentDetail,
    ) -> Result<(reqwest::Method, &'static str, Value), &'static str> {
        use reqwest::Method;
        self.check()?;
        let s = &now.summary;
        if self.hash != s.info_hash
            || self.added != s.added_at
            || self.private != now.is_private
            || self.name != s.name
            || self.path != s.save_path
            || self.category != s.category.as_deref().unwrap_or_default()
            || self.tags != s.tags
            || self.trackers != now.trackers
        {
            return Err("The torrent changed. Open Edit again and review the latest values.");
        }
        let v = self.value.trim();
        Ok(match self.op {
            Rename => (Method::PUT, "", json!({"name":v})),
            Category => (Method::PUT, "/category", json!({"category":v})),
            Move => (Method::PUT, "", json!({"save_path":v})),
            AddTag => (Method::POST, "/tags", json!({"tags":[v]})),
            DropTag => (
                Method::DELETE,
                "/tags",
                json!({"tags":[self.tags[self.index]]}),
            ),
            AddTracker => (Method::PATCH, "/trackers", json!({"add":[v]})),
            DropTracker => (
                Method::PATCH,
                "/trackers",
                json!({"remove":[self.trackers[self.index]]}),
            ),
            ChangeTracker => (
                Method::PATCH,
                "/trackers",
                json!({"edit":[{"orig_url":self.trackers[self.index],"new_url":v}]}),
            ),
        })
    }
    pub fn show(&mut self, ctx: &egui::Context) -> (bool, bool) {
        let (mut open, mut save) = (true, false);
        egui::Window::new("Edit torrent").open(&mut open).collapsible(false).vscroll(true).default_width(420.0).show(ctx,|ui|{
            ui.strong(&self.name);
            let old=self.op;
            ui.horizontal_wrapped(|ui|{
                for op in [Rename,Category,AddTag,DropTag,Move,AddTracker,ChangeTracker,DropTracker] {
                    ui.add_enabled_ui(self.supported(op),|ui|{ui.selectable_value(&mut self.op,op,op.label());})
                        .response.on_disabled_hover_text("The server has not advertised support for this action.");
                }
            });
            if old!=self.op{
                self.index=0;
                self.confirmed=false;
                self.value=match self.op {Rename=>self.name.clone(),Category=>self.category.clone(),Move=>self.path.clone(),_=>String::new()};
            }
            ui.separator();
            if self.op.tracker() {
                ui.label(if self.private {"Private torrent. Only use trackers authorized by this site. Tracker URLs may contain your passkey."} else {"Tracker URLs can include credentials. Only the host is shown."});
            }
            if matches!(self.op,DropTag|DropTracker|ChangeTracker){
                let before=self.index;
                let rows=if self.op==DropTag{&self.tags}else{&self.trackers};
                for (i,t) in rows.iter().enumerate(){
                    let label=if self.op==DropTag{t.clone()}else{format!("{}. {}",i+1,endpoint(t))};
                    ui.radio_value(&mut self.index,i,label);
                }
                if before!=self.index {self.confirmed=false;}
            }
            if !matches!(self.op,DropTag|DropTracker) {
                let label=ui.label(match self.op {
                    Move=>"Destination folder on this server. This moves the torrent data.",
                    Category=>"Category name. Leave empty to clear. This only changes the label.",
                    Rename=>"Display name. Files on disk keep their names.",
                    AddTag=>"New tag",_=>"New tracker URL"
                });
                let input=ui.add(egui::TextEdit::singleline(&mut self.value).password(self.op.tracker()).desired_width(f32::INFINITY)).labelled_by(label.id);
                if input.changed(){self.confirmed=false;}
                if self.op.tracker()&&!self.value.is_empty(){ui.label(endpoint(self.value.trim()));}
            }
            if let Err(why)=self.check(){ui.label(why);return;}
            let guarded=self.op.tracker()||self.op==Move;
            if guarded{ui.checkbox(&mut self.confirmed,"I checked the destination and want to apply this change");}
            save=ui.add_enabled(!guarded||self.confirmed,egui::Button::new(self.op.label())).clicked();
        });
        (open && !save, save)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn tracker_display_omits_all_credentials() {
        assert_eq!(
            endpoint("https://user:secret@example.test:8080/passkey/announce?ticket=private"),
            "https://example.test:8080"
        );
        assert_eq!(endpoint("invalid/passkey"), "Unknown tracker");
    }
}
