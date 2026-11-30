use std::any::Any;
use std::collections::BTreeMap;
use std::fmt::Debug;
use std::io::{self, Write};
use std::panic::{AssertUnwindSafe, catch_unwind};

pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Self(seed)
    }

    pub fn below(&mut self, limit: u64) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut bits = self.0;
        bits = (bits ^ (bits >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        bits = (bits ^ (bits >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        (bits ^ (bits >> 31)) % limit
    }
}

#[derive(Default)]
pub struct Counts(BTreeMap<&'static str, usize>);

impl Counts {
    pub fn hit(&mut self, kind: &'static str) {
        *self.0.entry(kind).or_default() += 1;
    }
}

fn message(error: Box<dyn Any + Send>) -> String {
    if let Some(text) = error.downcast_ref::<String>() {
        text.clone()
    } else {
        error
            .downcast_ref::<&str>()
            .copied()
            .unwrap_or("panic")
            .into()
    }
}

pub fn exercise<T: Clone + Debug, Settings: Copy + Debug>(
    seeds: u64,
    generate: impl Fn(u64) -> (Settings, Vec<T>),
    check: impl Fn(Settings, &[T], &mut Counts),
    required: &[&str],
) {
    let mut counts = Counts::default();
    for seed in 0..seeds {
        let (settings, steps) = generate(seed);
        let attempt = |trial: &[T], counts: &mut Counts| {
            catch_unwind(AssertUnwindSafe(|| check(settings, trial, counts))).map_err(message)
        };
        if let Err(mut failure) = attempt(&steps, &mut counts) {
            let original_len = steps.len();
            let mut reduced = steps;
            let mut width = reduced.len().div_ceil(2);
            while width > 0 {
                let mut start = 0;
                while start < reduced.len() {
                    let mut trial = reduced.clone();
                    trial.drain(start..(start + width).min(trial.len()));
                    if let Err(other) = attempt(&trial, &mut Counts::default())
                        && other.lines().next() == failure.lines().next()
                    {
                        failure = other;
                        reduced = trial;
                        start = 0;
                    } else {
                        start += width;
                    }
                }
                width /= 2;
            }
            panic!(
                "seed {seed}, reduced {original_len} to {} steps: {failure}\nsettings {settings:?}\n{reduced:?}",
                reduced.len()
            );
        }
    }
    writeln!(io::stdout().lock(), "{seeds} seeds: {:?}", counts.0).expect("write coverage");
    for kind in required {
        assert!(counts.0.contains_key(kind), "no coverage for {kind}");
    }
}
