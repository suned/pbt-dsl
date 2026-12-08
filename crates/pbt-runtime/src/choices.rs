//! The choice source every generator draws from (ADR 0008).
//!
//! A test case is fully described by the sequence of choices it drew. In random mode the choices come from
//! a seeded generator. In replay mode they come from a recorded sequence: past its end every choice is 0,
//! and a recorded value above the requested bound is clamped to it. A test case that builds on another
//! replays that one's choices, then draws at random (ADR 0057). Either way, the choices actually drawn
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

impl Record {
    /// The spans no other span contains, such as a stateful test case's commands, in order.
    pub fn outermost(&self) -> Vec<Span> {
        let mut outer: Vec<Span> = self
            .spans
            .iter()
            .filter(|s| {
                !self
                    .spans
                    .iter()
                    .any(|t| t.start <= s.start && s.end <= t.end && t.len() > s.len())
            })
            .copied()
            .collect();
        outer.sort_by_key(|s| s.start);
        outer.dedup_by_key(|s| (s.start, s.end));
        outer
    }
}

#[derive(Debug)]
enum Source {
    Random(Rng),
    Replay(Vec<u64>),
    /// Replays the recorded choices, then draws at random.
    Extend(Vec<u64>, Rng),
}

#[derive(Debug)]
pub struct Choices {
    source: Source,
    record: Record,
    open: Vec<usize>,
    /// Whether the test case ended by choosing to stop, rather than at its limit or with nothing to do.
    pub(crate) stopped: bool,
    /// Values the next draws take while generating, in order, and whether draws after them take 0: a path
    /// found in the model, replayed as the start of a test case (ADR 0058). What is drawn is recorded as
    /// any choice, so the test case replays and shrinks as any.
    steer: std::collections::VecDeque<u64>,
    steer_zero: bool,
    /// Whether this is a replay confirming a shrunk failure, in which the services' output is recorded
    /// (ADR 0079).
    confirming: bool,
}

impl Choices {
    pub fn random(seed: u64) -> Self {
        Self::with_source(Source::Random(Rng::new(seed)))
    }

    /// Replays `prefix`, an earlier test case's choices, then draws at random from `seed` (ADR 0057).
    pub fn extend(prefix: &[u64], seed: u64) -> Self {
        Self::with_source(Source::Extend(prefix.to_vec(), Rng::new(seed)))
    }

    pub fn replay(choices: &[u64]) -> Self {
        Self::with_source(Source::Replay(choices.to_vec()))
    }

    /// [`Choices::replay`], for a replay that confirms a shrunk failure (ADR 0079).
    pub fn confirming(choices: &[u64]) -> Self {
        Choices {
            confirming: true,
            ..Self::replay(choices)
        }
    }

    /// Whether this is a replay that confirms a shrunk failure.
    pub fn is_confirming(&self) -> bool {
        self.confirming
    }

    fn with_source(source: Source) -> Self {
        Choices {
            source,
            record: Record::default(),
            open: Vec::new(),
            stopped: false,
            steer: std::collections::VecDeque::new(),
            steer_zero: false,
            confirming: false,
        }
    }

    /// Draws a value in `[0, bound]`. Generators must map 0 to their simplest value.
    pub fn draw(&mut self, bound: u64) -> u64 {
        self.draw_among(bound, &[])
    }

    /// Draws a value in `[0, bound]`, one of `among` when it is drawn at random and `among` is not empty. A
    /// replayed choice is the recorded one, whatever `among` holds, so a value means the same either way
    /// (ADR 0057).
    pub fn draw_among(&mut self, bound: u64, among: &[u64]) -> u64 {
        let i = self.record.drawn.len();
        let random = |rng: &mut Rng| match among {
            [] => rng.up_to(bound),
            _ => among[rng.up_to(among.len() as u64 - 1) as usize].min(bound),
        };
        if self.generating() && (self.steer_zero || !self.steer.is_empty()) {
            let value = self.steer.pop_front().unwrap_or(0).min(bound);
            self.record.drawn.push(value);
            return value;
        }
        let value = match &mut self.source {
            Source::Random(rng) => random(rng),
            Source::Replay(choices) => choices.get(i).copied().unwrap_or(0).min(bound),
            Source::Extend(prefix, rng) => match prefix.get(i) {
                Some(&v) => v.min(bound),
                None => random(rng),
            },
        };
        self.record.drawn.push(value);
        value
    }

    /// Whether the next choice is drawn at random, rather than read from a record: a replay never is, and a
    /// test case that builds on another is once it has replayed that one's choices.
    pub fn generating(&self) -> bool {
        match &self.source {
            Source::Random(_) => true,
            Source::Replay(_) => false,
            Source::Extend(prefix, _) => self.record.drawn.len() >= prefix.len(),
        }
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

    /// Makes the next draws, while generating, take `values` in order.
    pub fn steer(&mut self, values: &[u64]) {
        self.steer.extend(values);
    }

    /// Whether draws are being steered (ADR 0058).
    pub fn steering(&self) -> bool {
        self.steer_zero || !self.steer.is_empty()
    }

    /// Makes every draw while generating take 0 when no steered value is left, or stops steering
    /// altogether.
    pub fn steer_rest_zero(&mut self, on: bool) {
        self.steer_zero = on;
        if !on {
            self.steer.clear();
        }
    }

    pub fn drawn(&self) -> &[u64] {
        &self.record.drawn
    }

    pub fn into_record(self) -> Record {
        self.record
    }
}
