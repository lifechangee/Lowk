use serde_json::json;

const ANSWER_REMOVED: &str = "[earlier answer removed: it may quote a document that was withdrawn]";

fn cut(value: &mut serde_json::Value, openings: &[String]) {
    let serde_json::Value::String(text) = value else {
        return;
    };
    for open in openings {
        let close = if open.starts_with("<folder") {
            "</folder>\n"
        } else {
            "</chunk>\n"
        };
        while let Some(a) = text.find(open.as_str()) {
            let Some(len) = text[a..].find(close) else { break };
            text.replace_range(a..a + len + close.len(), "");
        }
    }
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
    compactions: Vec<CompactionEvent>,
}

impl ChatLedger {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn append(&mut self, serialized: String) {
        self.messages.push(serialized);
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

    pub(crate) fn from_parts(messages: Vec<String>, compactions: Vec<CompactionEvent>) -> Self {
        Self {
            messages,
            compactions,
        }
    }

    pub fn withdraw(&mut self, openings: &[String]) {
        for m in self.messages.iter_mut().skip(1) {
            let Ok(mut v) = serde_json::from_str::<serde_json::Value>(m) else {
                continue;
            };
            if v["role"] == "assistant" {
                v["content"] = ANSWER_REMOVED.into();
            } else if let Some(parts) = v["content"].as_array_mut() {
                for p in parts {
                    cut(&mut p["text"], openings);
                }
            } else {
                cut(&mut v["content"], openings);
            }
            *m = v.to_string();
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
