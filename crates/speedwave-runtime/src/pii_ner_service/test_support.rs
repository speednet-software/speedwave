use super::server::SpanDetector;
use speedwave_pii_ner::{Label, Span};

pub(super) struct FakeDetector;

impl SpanDetector for FakeDetector {
    fn detect_batch(&self, texts: &[&str]) -> Result<Vec<Vec<Span>>, String> {
        Ok(texts
            .iter()
            .map(|t| {
                t.find("Kowalski")
                    .map(|start| {
                        vec![Span {
                            start,
                            end: start + "Kowalski".len(),
                            label: Label::Surname,
                            confidence: 0.99,
                        }]
                    })
                    .unwrap_or_default()
            })
            .collect())
    }

    fn description(&self) -> String {
        "fake".into()
    }
}
