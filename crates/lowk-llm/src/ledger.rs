use serde_json::{json, Value};
use std::collections::HashSet;

const ANSWER_REMOVED: &str = "[earlier answer removed: it may quote a document that was withdrawn]";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Block {
    pub id: String,
    pub pinned: bool,
    pub n: u32,
    pub text: String,
}

#[derive(Default, Debug, Clone)]
pub(crate) struct Entry {
    blocks: Vec<Block>,
    pub(crate) replaced: Vec<(String, Entry)>,
}

impl Entry {
    fn collect<'a>(&'a self, out: &mut Vec<&'a Block>) {
        out.extend(&self.blocks);
        for (_, e) in &self.replaced {
            e.collect(out);
        }
    }

    fn holds(&self, dead: &HashSet<&str>) -> bool {
        self.blocks.iter().any(|b| dead.contains(b.text.as_str()))
            || self.replaced.iter().any(|(_, e)| e.holds(dead))
    }
}

fn restore(
    message: String,
    entry: Entry,
    dead: &HashSet<&str>,
    after_cut: &mut bool,
    out: &mut Vec<(String, Entry)>,
) {
    if !entry.replaced.is_empty() && (*after_cut || entry.holds(dead)) {
        for (m, e) in entry.replaced {
            restore(m, e, dead, after_cut, out);
        }
    } else {
        *after_cut |= entry.holds(dead);
        out.push((message, entry));
    }
}

fn cut(value: &mut Value, dead: &HashSet<&str>) {
    let Value::String(text) = value else { return };
    for block in dead {
        *text = text.replace(block, "");
    }
    *text = text.replace("<pinned>\n</pinned>\n", "");
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompactionEvent {
    pub replaced: usize,
    pub tokens_before: usize,
    pub tokens_after: usize,
    pub summarized: bool,
}

#[derive(Default, Debug, Clone)]
pub struct ChatLedger {
    messages: Vec<String>,
    entries: Vec<Entry>,
    compactions: Vec<CompactionEvent>,
}

impl ChatLedger {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn append(&mut self, serialized: String) {
        self.append_blocks(serialized, Vec::new());
    }

    pub fn append_blocks(&mut self, serialized: String, blocks: Vec<Block>) {
        self.messages.push(serialized);
        self.entries.push(Entry {
            blocks,
            replaced: Vec::new(),
        });
    }

    pub fn append_system(&mut self, text: &str) {
        self.append(json!({ "role": "system", "content": text }).to_string());
    }

    pub fn append_user(&mut self, text: &str) {
        self.append(json!({ "role": "user", "content": text }).to_string());
    }

    pub fn append_assistant(&mut self, text: &str) {
        self.append(json!({ "role": "assistant", "content": text }).to_string());
    }

    pub fn messages(&self) -> &[String] {
        &self.messages
    }

    pub fn compactions(&self) -> &[CompactionEvent] {
        &self.compactions
    }

    pub fn blocks(&self) -> impl Iterator<Item = &Block> {
        self.entries.iter().flat_map(|e| &e.blocks)
    }

    pub fn blocks_and_summarized(&self) -> Vec<&Block> {
        let mut out = Vec::new();
        for e in &self.entries {
            e.collect(&mut out);
        }
        out
    }

    pub fn set_system(&mut self, serialized: String) {
        if let Some(first) = self.messages.first_mut() {
            *first = serialized;
        }
    }

    pub(crate) fn turns(&self) -> Vec<(String, Entry)> {
        self.messages
            .iter()
            .cloned()
            .zip(self.entries.iter().cloned())
            .collect()
    }

    pub(crate) fn set_compactions(&mut self, compactions: Vec<CompactionEvent>) {
        self.compactions = compactions;
    }

    pub(crate) fn from_turns(turns: Vec<(String, Entry)>, compactions: Vec<CompactionEvent>) -> Self {
        let (messages, entries) = turns.into_iter().unzip();
        Self {
            messages,
            entries,
            compactions,
        }
    }

    pub fn withdraw(&mut self, dead: &HashSet<&str>) {
        if dead.is_empty() {
            return;
        }
        let mut turns = Vec::new();
        let mut after_cut = false;
        for (m, e) in std::mem::take(&mut self.messages)
            .into_iter()
            .zip(std::mem::take(&mut self.entries))
        {
            restore(m, e, dead, &mut after_cut, &mut turns);
        }
        let first = turns
            .iter()
            .position(|(_, e)| e.blocks.iter().any(|b| dead.contains(b.text.as_str())));
        for (i, (mut m, mut e)) in turns.into_iter().enumerate() {
            if first.is_some_and(|f| i >= f) {
                if let Ok(mut v) = serde_json::from_str::<Value>(&m) {
                    if v["role"] == "assistant" {
                        v["content"] = ANSWER_REMOVED.into();
                    } else if let Some(parts) = v["content"].as_array_mut() {
                        for p in parts {
                            cut(&mut p["text"], dead);
                        }
                    } else {
                        cut(&mut v["content"], dead);
                    }
                    m = v.to_string();
                }
                e.blocks.retain(|b| !dead.contains(b.text.as_str()));
            }
            self.messages.push(m);
            self.entries.push(e);
        }
    }

    pub fn drop_images(&mut self) {
        for m in &mut self.messages {
            if !m.contains("data:image/") {
                continue;
            }
            let Ok(mut v) = serde_json::from_str::<serde_json::Value>(m) else {
                continue;
            };
            let Some(parts) = v.get_mut("content").and_then(|c| c.as_array_mut()) else {
                continue;
            };
            for p in parts.iter_mut().filter(|p| p["type"] == "image_url") {
                *p = json!({"type":"text","text":"[screenshot omitted from history]"});
            }
            *m = v.to_string();
        }
    }

    pub fn len(&self) -> usize {
        self.messages.len()
    }

    pub fn is_empty(&self) -> bool {
        self.messages.is_empty()
    }

    pub fn to_json_array(&self) -> String {
        format!("[{}]", self.messages.join(","))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dropping_images_keeps_the_text_and_the_roles() {
        let mut l = ChatLedger::default();
        l.append_system("sys");
        l.append(
            json!({"role":"user","content":[
                {"type":"text","text":"look"},
                {"type":"text","text":"screenshot 1"},
                {"type":"image_url","image_url":{"url":"data:image/jpeg;base64,AAAA"}}]})
            .to_string(),
        );
        l.append_assistant("seen");
        l.drop_images();
        let all = l.to_json_array();
        assert!(!all.contains("data:image/") && !all.contains("AAAA"));
        let v: serde_json::Value = serde_json::from_str(&all).unwrap();
        assert_eq!(v[1]["content"][0]["text"], "look");
        assert_eq!(v[1]["content"][1]["text"], "screenshot 1");
        assert_eq!(v[1]["content"][2]["type"], "text");
        assert_eq!(v[2]["content"], "seen");
        assert_eq!(v[0]["content"], "sys");
    }

    #[test]
    fn ledger_prefix_is_stable() {
        let mut l = ChatLedger::default();
        l.append_system("sys");
        l.append_user("привет \"мир\"");
        let before = l.to_json_array();
        l.append_assistant("ok");
        l.append_user("next");
        let after = l.to_json_array();
        assert!(after.starts_with(&before[..before.len() - 1]));
        assert_eq!(l.len(), 4);
        let v: serde_json::Value = serde_json::from_str(&after).unwrap();
        assert_eq!(v[1]["content"], "привет \"мир\"");
    }
}
