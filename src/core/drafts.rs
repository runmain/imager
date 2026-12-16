//! 草稿仅驻留内存。文本编辑不改 revision，只有需要重置编辑器的事件才推进版本。

use std::collections::HashMap;

#[derive(Default)]
pub struct DraftStore {
    by_id: HashMap<i64, String>,
    unassigned: String,
    active: Option<i64>,
    pub revision: u64,
}

impl DraftStore {
    pub fn get(&self, active_id: Option<i64>) -> &str {
        match active_id {
            Some(id) => self.by_id.get(&id).map_or("", String::as_str),
            None => &self.unassigned,
        }
    }

    pub fn get_mut(&mut self, active_id: Option<i64>) -> &mut String {
        match active_id {
            Some(id) => self.by_id.entry(id).or_default(),
            None => &mut self.unassigned,
        }
    }

    pub fn set(&mut self, active_id: Option<i64>, text: String) {
        *self.get_mut(active_id) = text;
    }

    pub fn on_select(&mut self, new_id: Option<i64>) {
        if self.active != new_id {
            self.active = new_id;
            self.revision += 1;
        }
    }

    pub fn on_delete(&mut self, deleted_id: i64, next_active_id: Option<i64>) {
        self.by_id.remove(&deleted_id);
        self.active = next_active_id;
        if next_active_id.is_none() {
            self.unassigned.clear();
        }
        self.revision += 1;
    }

    pub fn clear_active(&mut self, active_id: Option<i64>) {
        self.get_mut(active_id).clear();
        self.revision += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::DraftStore;

    #[test]
    fn edits_are_isolated_and_only_editor_resets_bump_revision() {
        let mut drafts = DraftStore::default();
        drafts.set(None, "临时".into());
        let initial = drafts.revision;
        drafts.on_select(None);
        assert_eq!(drafts.revision, initial);
        drafts.on_select(Some(1));
        let selected = drafts.revision;
        assert!(selected > initial);
        drafts.get_mut(Some(1)).push_str("第一条");
        drafts.on_select(Some(1));
        assert_eq!(drafts.revision, selected);
        drafts.on_select(Some(2));
        assert_eq!(drafts.get(Some(2)), "");
        drafts.set(Some(2), "第二条".into());
        let edited = drafts.revision;
        drafts.clear_active(Some(2));
        assert!(drafts.revision > edited);
        assert_eq!(drafts.get(Some(2)), "");
        assert_eq!(drafts.get(None), "临时");
        drafts.on_delete(2, Some(1));
        assert_eq!(drafts.get(Some(1)), "第一条");
        let deleted = drafts.revision;
        drafts.on_select(Some(1));
        assert_eq!(drafts.revision, deleted);
        drafts.on_delete(1, None);
        assert!(drafts.revision > deleted);
        assert_eq!(drafts.get(Some(1)), "");
        assert_eq!(drafts.get(None), "");
    }
}
