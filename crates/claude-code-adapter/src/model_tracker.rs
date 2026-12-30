pub(crate) const SYNTHETIC_MODEL: &str = "<synthetic>";

#[derive(Default)]
pub(crate) struct SessionModelTracker {
    last: Option<String>,
}

impl SessionModelTracker {
    pub(crate) fn observe_init(&mut self, model: &str) {
        if !model.is_empty() {
            self.last = Some(model.to_string());
        }
    }

    pub(crate) fn observe_assistant(&mut self, model: &str) {
        if !model.is_empty() && model != SYNTHETIC_MODEL {
            self.last = Some(model.to_string());
        }
    }

    pub(crate) fn resolve(&self) -> Option<&str> {
        self.last.as_deref()
    }
}
