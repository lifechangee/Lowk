use lowk_types::*;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TemplateSet(Vec<Template>);

impl TemplateSet {
    pub fn defaults() -> Self {
        Self(default_templates())
    }

    pub fn from_settings(s: &Settings) -> Self {
        Self(s.templates.clone())
    }

    pub fn into_vec(self) -> Vec<Template> {
        self.0
    }

    pub fn all(&self) -> &[Template] {
        &self.0
    }

    pub fn get(&self, id: &str) -> Option<&Template> {
        self.0.iter().find(|t| t.id == id)
    }

    pub fn resolve<'a>(&'a self, folder_default: Option<&str>, global_default: &str) -> Option<&'a Template> {
        folder_default
            .and_then(|i| self.get(i))
            .or_else(|| self.get(global_default))
            .or_else(|| self.get(TEMPLATE_BRIEF))
            .or_else(|| self.0.first())
    }

    pub fn upsert(&mut self, t: Template) -> Result<()> {
        if t.id.trim().is_empty() || t.instruction.trim().is_empty() {
            return Err(AppError::new(ErrorCode::InvalidArgument).with_detail("template needs id and text"));
        }
        match self.0.iter_mut().find(|x| x.id == t.id) {
            Some(x) => *x = t,
            None => self.0.push(t),
        }
        Ok(())
    }

    pub fn remove(&mut self, id: &str) -> Result<()> {
        if Self::defaults().get(id).is_some() {
            return Err(AppError::new(ErrorCode::InvalidArgument).with_detail("built-in template"));
        }
        self.0.retain(|t| t.id != id);
        Ok(())
    }

    pub fn ensure_builtin(&mut self) {
        for d in Self::defaults().0 {
            if self.get(&d.id).is_none() {
                self.0.push(d);
            }
        }
    }

    pub fn reset(&mut self, id: &str) {
        if let Some(d) = Self::defaults().get(id).cloned() {
            let _ = self.upsert(d);
        }
    }

    pub fn duplicate(&mut self, id: &str, new_id: &str) -> Result<()> {
        let i = self
            .0
            .iter()
            .position(|t| t.id == id)
            .ok_or_else(|| AppError::new(ErrorCode::NotFound))?;
        if self.get(new_id).is_some() {
            return Err(AppError::new(ErrorCode::InvalidArgument).with_detail("id taken"));
        }
        let mut c = self.0[i].clone();
        c.id = new_id.into();
        let mut ru = format!("{} (копия)", c.names.ru);
        let mut en = format!("{} (copy)", c.names.en);
        while self
            .0
            .iter()
            .any(|t| t.names.ru.eq_ignore_ascii_case(&ru) || t.names.en.eq_ignore_ascii_case(&en))
        {
            ru.push('+');
            en.push('+');
        }
        c.names = LocalizedName { ru, en };
        self.0.insert(i + 1, c);
        Ok(())
    }

    pub fn move_to(&mut self, id: &str, to: usize) -> Result<()> {
        let i = self
            .0
            .iter()
            .position(|t| t.id == id)
            .ok_or_else(|| AppError::new(ErrorCode::NotFound))?;
        let t = self.0.remove(i);
        self.0.insert(to.min(self.0.len()), t);
        Ok(())
    }

    pub fn restore_builtins(&mut self) {
        for d in Self::defaults().0 {
            match self.0.iter_mut().find(|t| t.id == d.id) {
                Some(t) => *t = d,
                None => self.0.push(d),
            }
        }
    }

    pub fn to_patch(&self) -> SettingsPatch {
        SettingsPatch(serde_json::json!({ "templates": self.0 }))
    }
}
