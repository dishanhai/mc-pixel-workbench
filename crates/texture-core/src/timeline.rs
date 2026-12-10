use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::{animation, Animation, Error, Result};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum TimelineAction {
    Time { step: usize, ticks: Option<u32> },
    Move { step: usize, to: usize },
    Duplicate { step: usize },
    Insert { at: usize, source: u32 },
    Remove { step: usize },
    Reset,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TimelineView {
    pub saved: Animation,
    pub step_keys: Vec<u32>,
    pub overrides: Vec<Option<u32>>,
    pub default_ticks: u32,
    pub dirty: bool,
    pub can_append: bool,
}

#[derive(Clone, Debug, PartialEq)]
struct Entry {
    key: u32,
    value: Value,
}

#[derive(Debug)]
pub(crate) struct Timeline {
    root: Value,
    saved: Animation,
    baseline: Vec<Entry>,
    draft: Vec<Entry>,
    next: u32,
}

fn invalid(message: impl Into<String>) -> Error {
    Error::InvalidEdit(message.into())
}

impl Timeline {
    pub(crate) fn load(metadata: &[u8], saved: Animation) -> Result<Self> {
        let root: Value = serde_json::from_slice(metadata).map_err(|e| invalid(e.to_string()))?;
        let explicit = root["animation"]["frames"]
            .as_array()
            .filter(|a| !a.is_empty());
        let draft: Vec<_> = saved
            .frames
            .iter()
            .enumerate()
            .map(|(i, frame)| Entry {
                key: i as u32,
                value: explicit.map_or_else(|| json!(frame.index), |a| a[i].clone()),
            })
            .collect();
        Ok(Self {
            root,
            saved,
            baseline: draft.clone(),
            next: draft.len() as u32,
            draft,
        })
    }

    pub(crate) fn dirty(&self) -> bool {
        self.draft
            .iter()
            .map(|e| &e.value)
            .ne(self.baseline.iter().map(|e| &e.value))
    }

    pub(crate) fn view(&self, can_append: bool) -> TimelineView {
        TimelineView {
            saved: self.saved.clone(),
            step_keys: self.draft.iter().map(|e| e.key).collect(),
            overrides: self
                .draft
                .iter()
                .map(|e| e.value["time"].as_u64().map(|n| n as u32))
                .collect(),
            default_ticks: self.root["animation"]["frametime"].as_u64().unwrap_or(1) as u32,
            dirty: self.dirty(),
            can_append,
        }
    }

    pub(crate) fn edit(
        &mut self,
        action: TimelineAction,
        width: u32,
        height: u32,
    ) -> Result<Option<Animation>> {
        let mut draft = self.draft.clone();
        let mut next = self.next;
        match action {
            TimelineAction::Reset => draft.clone_from(&self.baseline),
            TimelineAction::Time { step, ticks } => {
                let entry = draft
                    .get_mut(step)
                    .ok_or_else(|| invalid("Playback step not found."))?;
                if let Some(ticks) = ticks {
                    if let Some(obj) = entry.value.as_object_mut() {
                        obj.insert("time".into(), json!(ticks));
                    } else {
                        entry.value = json!({"index":entry.value,"time":ticks});
                    }
                } else if let Some(obj) = entry.value.as_object_mut() {
                    if obj.remove("time").is_some()
                        && obj.len() == 1
                        && !self
                            .baseline
                            .iter()
                            .any(|e| e.key == entry.key && e.value.is_object())
                    {
                        entry.value = entry.value["index"].clone();
                    }
                }
            }
            TimelineAction::Move { step, to } => {
                if step >= draft.len() || to >= draft.len() {
                    return Err(invalid("Playback step not found."));
                }
                let entry = draft.remove(step);
                draft.insert(to, entry);
            }
            TimelineAction::Duplicate { step } => {
                let value = draft
                    .get(step)
                    .ok_or_else(|| invalid("Playback step not found."))?
                    .value
                    .clone();
                draft.insert(step + 1, Entry { key: next, value });
                next = next
                    .checked_add(1)
                    .ok_or_else(|| invalid("Reopen the texture to continue adding steps."))?;
            }
            TimelineAction::Insert { at, source } => {
                if at > draft.len() {
                    return Err(invalid("Playback insertion position not found."));
                }
                draft.insert(
                    at,
                    Entry {
                        key: next,
                        value: json!(source),
                    },
                );
                next = next
                    .checked_add(1)
                    .ok_or_else(|| invalid("Reopen the texture to continue adding steps."))?;
            }
            TimelineAction::Remove { step } => {
                if step >= draft.len() || draft.len() == 1 {
                    return Err(invalid("Keep at least one playback step."));
                }
                draft.remove(step);
            }
        }
        if draft == self.draft {
            return Ok(None);
        }
        let (_, animation) = self.serialize(&draft, width, height, None)?;
        self.draft = draft;
        self.next = next;
        Ok(Some(animation))
    }

    pub(crate) fn save_bytes(&self, width: u32, height: u32) -> Result<(Vec<u8>, Animation)> {
        self.serialize(&self.draft, width, height, None)
    }

    pub(crate) fn save_baseline(&mut self, animation: Animation) {
        self.saved = animation;
        self.baseline.clone_from(&self.draft);
    }

    pub(crate) fn append_bytes(
        &self,
        width: u32,
        height: u32,
        at: usize,
    ) -> Result<(Vec<u8>, Animation)> {
        if at > self.draft.len() {
            return Err(invalid("Playback insertion position not found."));
        }
        let frame = height / self.saved.frame_height - 1;
        let mut entries = self.draft.clone();
        entries.insert(
            at,
            Entry {
                key: self.next,
                value: json!(frame),
            },
        );
        self.serialize(
            &entries,
            width,
            height,
            Some((self.saved.frame_width, self.saved.frame_height)),
        )
    }

    fn serialize(
        &self,
        entries: &[Entry],
        width: u32,
        height: u32,
        geometry: Option<(u32, u32)>,
    ) -> Result<(Vec<u8>, Animation)> {
        let mut root = self.root.clone();
        let obj = root["animation"]
            .as_object_mut()
            .expect("validated animation");
        obj.insert(
            "frames".into(),
            Value::Array(entries.iter().map(|e| e.value.clone()).collect()),
        );
        if let Some((w, h)) = geometry {
            obj.insert("width".into(), json!(w));
            obj.insert("height".into(), json!(h));
        }
        let bytes = serde_json::to_vec(&root).map_err(|e| invalid(e.to_string()))?;
        let resolved = animation::parse(Some(&bytes), width, height)
            .map_err(invalid)?
            .expect("animation section retained");
        Ok((bytes, resolved))
    }
}
