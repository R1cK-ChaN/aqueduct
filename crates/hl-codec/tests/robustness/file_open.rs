use std::cell::Cell;

use hl_codec::rawlog::{FORMAT_VERSION, FileOpen, FileOpenError, Record, RecordKind};
use serde_json::Value;

use super::{Cases, I64_LIMITS, U32_LIMITS, U64_LIMITS};

const NUMBERED: &[u8] = br#"{"source":"test-feed","event":"file_open","format":1,"process_start_wall_ns":-99,"file_seq":7,"url":"feed","extra":[]}"#;
const LEGACY: &[u8] = br#"{"event":"file_open","process_start_wall_ns":-6}"#;

fn record(payload: &[u8]) -> Record {
    Record {
        kind: RecordKind::Meta,
        recv_wall_ns: -77,
        recv_mono_ns: 350,
        payload: payload.to_vec(),
    }
}

#[derive(Default)]
struct Reached {
    fields: Cell<usize>,
    keys: Cell<usize>,
}

impl Reached {
    // Return whether the header supplied a readable chain position.
    fn check(&self, record: &Record) -> bool {
        let result = FileOpen::parse(record);
        let meta = serde_json::from_slice::<Value>(&record.payload);
        let is_open = record.kind == RecordKind::Meta
            && meta.as_ref().ok().and_then(|v| v["event"].as_str()) == Some("file_open");
        if !is_open {
            assert!(result.is_err());
            return false;
        }
        let mut meta = meta.expect("opening metadata");
        let supported_format = meta
            .get("format")
            .is_none_or(|value| value.as_u64() == Some(u64::from(FORMAT_VERSION)));
        let open = if supported_format {
            result.expect("supported header")
        } else {
            assert!(matches!(result, Err(FileOpenError::InvalidField("format"))));
            meta["format"] = Value::from(FORMAT_VERSION);
            FileOpen::parse(&Record {
                payload: serde_json::to_vec(&meta).expect("encode header"),
                ..record.clone()
            })
            .expect("exercise the remaining fields with a supported format")
        };
        self.fields.set(self.fields.get() + 1);
        assert_eq!(open.opened_wall_ns, record.recv_wall_ns);
        assert_eq!(open.opened_mono_ns, record.recv_mono_ns);
        assert_eq!(open.url(), meta["url"].as_str());
        assert_eq!(
            open.format_version().expect("validated format"),
            meta.get("format").map(|_| FORMAT_VERSION)
        );

        let source = meta["source"].as_str().filter(|s| !s.is_empty());
        let anchor = meta["process_start_wall_ns"].as_i64();
        let seq = meta["file_seq"].as_u64();
        let expected_key = source.zip(anchor);
        let valid = source.is_some() == meta.get("source").is_some()
            && anchor.is_some() == meta.get("process_start_wall_ns").is_some()
            && seq.is_some() == meta.get("file_seq").is_some()
            && (seq.is_none() || expected_key.is_some());
        let position = open.chain_position();
        assert_eq!(position.is_ok(), valid);
        let Ok(position) = position else { return false };
        self.keys.set(self.keys.get() + 1);
        assert_eq!(position.source.as_deref(), source);
        assert_eq!(position.process_start_wall_ns, anchor);
        assert_eq!(position.file_seq, seq);
        let key = position.key();
        assert_eq!(
            key.as_ref()
                .map(|key| (key.source.as_str(), key.process_start_wall_ns)),
            expected_key
        );
        supported_format
    }
}

#[test]
fn opening_record_damage() {
    let reached = Reached::default();
    let mut cases = Cases::new("FileOpen::parse");
    let check = |payload: &[u8]| {
        reached.check(&record(payload));
    };
    for (name, seed) in [("numbered header", NUMBERED), ("legacy header", LEGACY)] {
        assert!(Reached::default().check(&record(seed)), "valid seed {name}");
        cases.bytes(name, seed, &[], check);
        cases.json(name, seed, check);
    }

    for kind in [
        RecordKind::RecvText,
        RecordKind::RecvBinary,
        RecordKind::SentText,
    ] {
        cases.case(format_args!("opening metadata as {kind:?}"), || {
            reached.check(&Record {
                kind,
                ..record(NUMBERED)
            });
        });
    }
    for (wall, mono) in [(i64::MIN, u64::MAX), (i64::MAX, 0)] {
        cases.case(format_args!("receipt times {wall}, {mono}"), || {
            reached.check(&Record {
                recv_wall_ns: wall,
                recv_mono_ns: mono,
                ..record(NUMBERED)
            });
        });
    }

    for (field, other_fields, limits) in [
        ("format", "", U32_LIMITS.as_slice()),
        (
            "file_seq",
            r#","source":"test-feed","process_start_wall_ns":-99"#,
            U64_LIMITS.as_slice(),
        ),
        (
            "process_start_wall_ns",
            r#","source":"test-feed","file_seq":7"#,
            I64_LIMITS.as_slice(),
        ),
    ] {
        for (number, representable) in limits {
            let input = format!(r#"{{"event":"file_open"{other_fields},"{field}":{number}}}"#);
            cases.case(format_args!("{field} = {number}"), || {
                let has_position = reached.check(&record(input.as_bytes()));
                let expected = if field == "format" {
                    number.parse() == Ok(FORMAT_VERSION)
                } else {
                    *representable
                };
                assert_eq!(has_position, expected);
            });
        }
    }
    cases.finish();
    println!(
        "FileOpen field readers: {} damage cases",
        reached.fields.get()
    );
    println!("ChainPosition::key: {} damage cases", reached.keys.get());
}
