//! Deterministic damage tests for the public codec readers.

use std::fmt::Display;
use std::panic::{AssertUnwindSafe, catch_unwind};

use serde_json::Value;
use serde_json::value::RawValue;

#[path = "robustness/archive.rs"]
mod archive;
#[path = "robustness/binance.rs"]
mod binance;
#[path = "robustness/file_open.rs"]
mod file_open;
#[path = "robustness/identity.rs"]
mod identity;
#[path = "robustness/rawlog.rs"]
mod rawlog;
#[path = "robustness/rules.rs"]
mod rules;
#[path = "robustness/ws.rs"]
mod ws;

const FIXED_LIMITS: [(&str, bool); 4] = [
    ("-92233720368.54775809", false),
    ("-92233720368.54775808", true),
    ("92233720368.54775807", true),
    ("92233720368.54775808", false),
];
const I64_LIMITS: [(&str, bool); 4] = [
    ("-9223372036854775809", false),
    ("-9223372036854775808", true),
    ("9223372036854775807", true),
    ("9223372036854775808", false),
];
const U32_LIMITS: [(&str, bool); 4] = [
    ("-1", false),
    ("0", true),
    ("4294967295", true),
    ("4294967296", false),
];
const U64_LIMITS: [(&str, bool); 4] = [
    ("-1", false),
    ("0", true),
    ("18446744073709551615", true),
    ("18446744073709551616", false),
];
const MILLIS_LIMITS: [(&str, bool); 6] = [
    ("-1", false),
    ("0", true),
    ("9223372036854", true),
    ("9223372036855", false),
    ("18446744073709551615", false),
    ("18446744073709551616", false),
];

struct Cases {
    reader: &'static str,
    count: usize,
    failures: Vec<String>,
}

impl Cases {
    fn new(reader: &'static str) -> Self {
        Self {
            reader,
            count: 0,
            failures: Vec::new(),
        }
    }

    fn case(&mut self, label: impl Display, check: impl FnOnce()) {
        self.count += 1;
        if let Err(panic) = catch_unwind(AssertUnwindSafe(check)) {
            let reason = panic
                .downcast_ref::<String>()
                .map(String::as_str)
                .or_else(|| panic.downcast_ref::<&str>().copied())
                .unwrap_or("non-string panic");
            self.failures.push(format!("{label}: {reason}"));
        }
    }

    fn bytes(&mut self, seed: &str, input: &[u8], boundaries: &[usize], check: impl Fn(&[u8])) {
        let len = input.len();
        let offsets = if len <= 64 * 1024 {
            (0..len).collect::<Vec<_>>()
        } else {
            let mut offsets = Vec::from_iter(0..4096);
            offsets.extend(len - 4096..len);
            for &boundary in boundaries {
                assert!(boundary <= len);
                offsets.extend(boundary.saturating_sub(8)..(boundary + 9).min(len));
            }
            offsets.sort_unstable();
            offsets.dedup();
            offsets
        };
        let mut damaged = input.to_vec();
        for offset in offsets {
            self.case(format_args!("{seed} cut at {offset}"), || {
                check(&input[..offset])
            });
            let original = input[offset];
            for byte in [0, 0xff, !original, original.wrapping_add(1)] {
                damaged[offset] = byte;
                self.case(format_args!("{seed} byte {offset} = {byte:#04x}"), || {
                    check(&damaged)
                });
            }
            damaged[offset] = original;
        }
    }

    // Replace the first member's value while preserving the other fields. Keep
    // duplicate keys and out-of-range number literals in their original form.
    fn json(&mut self, seed: &str, input: &[u8], check: impl Fn(&[u8])) {
        let text = std::str::from_utf8(input).expect("UTF-8 seed").trim();
        let (key, values) = text.split_once(':').expect("nonempty seed object");
        let mut stream = serde_json::Deserializer::from_str(values).into_iter::<&RawValue>();
        let first = stream
            .next()
            .expect("first value")
            .expect("valid JSON seed");
        let tail = &values[stream.byte_offset()..];
        for (label, value) in [
            (
                "deep nesting",
                format!("{}0{}", "[".repeat(256), "]".repeat(256)),
            ),
            ("long string", format!("\"{}\"", "x".repeat(64 * 1024))),
            ("long number", "9".repeat(16 * 1024)),
        ] {
            self.case(format_args!("{seed} {label}"), || {
                check(format!("{key}:{value}{tail}").as_bytes());
            });
        }
        let members = text.strip_prefix('{').expect("seed object");
        self.case(format_args!("{seed} duplicate key"), || {
            check(format!("{key}:{},{members}", first.get()).as_bytes());
        });
        self.case(format_args!("{seed} missing closing brace"), || {
            check(text.strip_suffix('}').expect("seed object").as_bytes());
        });
        let name = text.find('"').expect("field name") + 1;
        for (label, byte) in [("invalid UTF-8", 0xff), ("NUL", 0)] {
            let mut damaged = text.as_bytes().to_vec();
            damaged[name] = byte;
            self.case(format_args!("{seed} {label}"), || check(&damaged));
        }
    }

    // Splice a JSON token so even one more than u64::MAX reaches the parser exactly.
    fn field(
        &mut self,
        seed: &Value,
        path: &str,
        limits: &[(&str, bool)],
        accepts: impl Fn(&[u8]) -> bool,
    ) {
        let mut template = seed.clone();
        let field = template.pointer_mut(path).expect("seed field");
        let quoted = field.is_string();
        *field = Value::from("FIELD_VALUE");
        let template = template.to_string();
        let (prefix, suffix) = template
            .split_once(r#""FIELD_VALUE""#)
            .expect("field marker");
        for &(value, valid) in limits {
            let token = if quoted {
                Value::from(value).to_string()
            } else {
                value.to_owned()
            };
            self.case(format_args!("{path} = {value:.48}"), || {
                let input = format!("{prefix}{token}{suffix}");
                assert_eq!(accepts(input.as_bytes()), valid);
            });
        }
    }

    fn finish(self) {
        println!("{}: {} damage cases", self.reader, self.count);
        assert!(
            self.failures.is_empty(),
            "{}: {} failing cases\n{}",
            self.reader,
            self.failures.len(),
            self.failures.join("\n")
        );
    }
}

// Readers taking &str can only be called after UTF-8 validation succeeds.
fn text_boundary(input: &[u8], check: impl FnOnce(&str)) {
    if let Ok(text) = std::str::from_utf8(input) {
        check(text);
    }
}
