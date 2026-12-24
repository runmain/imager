//! 草稿仅驻留内存。文本编辑不改 revision，只有需要重置编辑器的事件才推进版本。

use std::collections::HashMap;

use crate::db::NewAttachment;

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

#[derive(Default)]
pub struct AttachmentDraftStore {
    by_id: HashMap<i64, Vec<NewAttachment>>,
    unassigned: Vec<NewAttachment>,
    active: Option<i64>,
    pub revision: u64,
}

impl AttachmentDraftStore {
    pub fn get(&self, active_id: Option<i64>) -> &[NewAttachment] {
        match active_id {
            Some(id) => self.by_id.get(&id).map_or(&[], Vec::as_slice),
            None => &self.unassigned,
        }
    }

    pub fn get_mut(&mut self, active_id: Option<i64>) -> &mut Vec<NewAttachment> {
        match active_id {
            Some(id) => self.by_id.entry(id).or_default(),
            None => &mut self.unassigned,
        }
    }

    pub fn push(&mut self, active_id: Option<i64>, att: NewAttachment) {
        self.get_mut(active_id).push(att);
        self.revision += 1;
    }

    pub fn remove(&mut self, active_id: Option<i64>, index: usize) -> Option<NewAttachment> {
        let list = self.get_mut(active_id);
        if index < list.len() {
            let removed = list.remove(index);
            self.revision += 1;
            Some(removed)
        } else {
            None
        }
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

    pub fn total_bytes(&self, active_id: Option<i64>) -> u64 {
        self.get(active_id).iter().map(|a| a.size_bytes).sum()
    }
}

#[derive(Default)]
pub struct ReferenceDraftStore {
    by_id: HashMap<
        i64,
        (
            Vec<crate::db::ReferenceRecord>,
            Option<crate::db::ReferenceRecord>,
        ),
    >,
    unassigned: (
        Vec<crate::db::ReferenceRecord>,
        Option<crate::db::ReferenceRecord>,
    ),
    active: Option<i64>,
    pub revision: u64,
}

impl ReferenceDraftStore {
    fn entry_mut(
        &mut self,
        active_id: Option<i64>,
    ) -> &mut (
        Vec<crate::db::ReferenceRecord>,
        Option<crate::db::ReferenceRecord>,
    ) {
        match active_id {
            Some(id) => self.by_id.entry(id).or_default(),
            None => &mut self.unassigned,
        }
    }

    fn entry(
        &self,
        active_id: Option<i64>,
    ) -> &(
        Vec<crate::db::ReferenceRecord>,
        Option<crate::db::ReferenceRecord>,
    ) {
        static EMPTY: (
            Vec<crate::db::ReferenceRecord>,
            Option<crate::db::ReferenceRecord>,
        ) = (Vec::new(), None);
        match active_id {
            Some(id) => self.by_id.get(&id).unwrap_or(&EMPTY),
            None => &self.unassigned,
        }
    }

    pub fn references(&self, active_id: Option<i64>) -> &[crate::db::ReferenceRecord] {
        &self.entry(active_id).0
    }

    pub fn mask(&self, active_id: Option<i64>) -> Option<&crate::db::ReferenceRecord> {
        self.entry(active_id).1.as_ref()
    }

    pub fn push_reference(&mut self, active_id: Option<i64>, rec: crate::db::ReferenceRecord) {
        self.entry_mut(active_id).0.push(rec);
        self.revision += 1;
    }

    pub fn remove_reference(
        &mut self,
        active_id: Option<i64>,
        index: usize,
    ) -> Option<crate::db::ReferenceRecord> {
        let refs = &mut self.entry_mut(active_id).0;
        if index < refs.len() {
            let removed = refs.remove(index);
            self.revision += 1;
            Some(removed)
        } else {
            None
        }
    }

    pub fn set_mask(&mut self, active_id: Option<i64>, rec: crate::db::ReferenceRecord) {
        self.entry_mut(active_id).1 = Some(rec);
        self.revision += 1;
    }

    pub fn clear_mask(&mut self, active_id: Option<i64>) {
        self.entry_mut(active_id).1 = None;
        self.revision += 1;
    }

    pub fn clear_active(&mut self, active_id: Option<i64>) {
        let entry = self.entry_mut(active_id);
        entry.0.clear();
        entry.1 = None;
        self.revision += 1;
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
            self.unassigned = (Vec::new(), None);
        }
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
