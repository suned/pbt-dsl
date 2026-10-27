//! The choice source every generator draws from (ADR 0008).
//!
//! A test case is fully described by the sequence of choices it drew. In random mode the choices come from
//! a seeded generator. In replay mode they come from a recorded sequence: past its end every choice is 0,
//! and a recorded value above the requested bound is clamped to it. Either way, the choices actually drawn
//! are recorded, along with spans that mark structural units such as one command or one string.

use crate::rng::Rng;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Span {
    pub start: usize,
    pub end: usize,
}

impl Span {
    pub fn len(&self) -> usize {
        self.end - self.start
    }

    pub fn is_empty(&self) -> bool {
        self.start == self.end
    }
}

/// The choices a test case drew, and the spans generators marked in them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Record {
    pub drawn: Vec<u64>,
    pub spans: Vec<Span>,
}

#[derive(Debug)]
enum Source {
    Random(Rng),
    Replay(Vec<u64>),
}

#[derive(Debug)]
pub struct Choices {
    source: Source,
    record: Record,
    open: Vec<usize>,
}

impl Choices {
    pub fn random(seed: u64) -> Self {
        Self::with_source(Source::Random(Rng::new(seed)))
    }

    pub fn replay(choices: &[u64]) -> Self {
        Self::with_source(Source::Replay(choices.to_vec()))
    }

    fn with_source(source: Source) -> Self {
        Choices {
            source,
            record: Record::default(),
            open: Vec::new(),
        }
    }

    /// Draws a value in `[0, bound]`. Generators must map 0 to their simplest value.
    pub fn draw(&mut self, bound: u64) -> u64 {
        let value = match &mut self.source {
            Source::Random(rng) => rng.up_to(bound),
            Source::Replay(choices) => {
                let i = self.record.drawn.len();
                choices.get(i).copied().unwrap_or(0).min(bound)
            }
        };
        self.record.drawn.push(value);
        value
    }

    /// Runs `f` inside a span, so that the shrinker can delete everything it drew at once.
    pub fn span<T>(&mut self, f: impl FnOnce(&mut Self) -> T) -> T {
        self.open.push(self.record.drawn.len());
        let result = f(self);
        let start = self.open.pop().expect("span start");
        let end = self.record.drawn.len();
        if end > start {
            self.record.spans.push(Span { start, end });
        }
        result
    }

    pub fn drawn(&self) -> &[u64] {
        &self.record.drawn
    }

    pub fn into_record(self) -> Record {
        self.record
    }
}
