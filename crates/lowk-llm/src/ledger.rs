use serde_json::json;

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
