use std::io::{self, Read};

use hl_codec::rawlog::{
    HEADER_LEN, MAX_PAYLOAD_LEN, ReadError, Record, RecordKind, RecordReader, write_record,
};

use super::Cases;

const RECORDING: &[u8] = include_bytes!("../fixtures/hl_ws_pons_20261124.hlrec");

fn sample() -> Vec<u8> {
    let mut bytes = Vec::new();
    for (kind, wall, mono, payload) in [
        (RecordKind::Meta, 1_000, 5, &br#"{"event":"file_open"}"#[..]),
        (RecordKind::RecvText, -7, u64::MAX, &b""[..]),
        (RecordKind::RecvBinary, i64::MAX, 0, &[0, 255, 10, 13][..]),
        (RecordKind::SentText, 2_000, 9, "ping \u{1F600}".as_bytes()),
    ] {
        write_record(&mut bytes, kind, wall, mono, payload).expect("valid sample record");
    }
    bytes
}

fn payload_length(input: &[u8]) -> u32 {
    u32::from_le_bytes(input[..4].try_into().expect("four length bytes"))
}

fn boundaries(input: &[u8]) -> Vec<usize> {
    let mut offsets = vec![0];
    let mut start = 0;
    while start < input.len() {
        start += HEADER_LEN + payload_length(&input[start..]) as usize;
        offsets.push(start);
    }
    assert_eq!(start, input.len(), "seed ends on a record boundary");
    offsets
}

fn check_records(
    mut input: &[u8],
    mut records: impl Iterator<Item = Result<Record, ReadError>>,
    stops_after_error: bool,
) -> Result<usize, ReadError> {
    for count in 0..=input.len() / HEADER_LEN {
        match records.next() {
            Some(Ok(record)) => {
                assert_eq!(record.kind.code(), input[4]);
                assert_eq!(record.recv_wall_ns.to_le_bytes(), input[5..13]);
                assert_eq!(record.recv_mono_ns.to_le_bytes(), input[13..21]);
                let len = payload_length(input) as usize;
                assert!(len <= MAX_PAYLOAD_LEN);
                assert_eq!(record.payload, input[HEADER_LEN..HEADER_LEN + len]);
                input = &input[HEADER_LEN + len..];
            }
            Some(Err(error)) => {
                if stops_after_error {
                    assert!(records.next().is_none(), "record after a read error");
                }
                return Err(error);
            }
            None => {
                assert!(input.is_empty(), "clean EOF within a record");
                return Ok(count);
            }
        }
    }
    panic!("record count exceeded the number of complete headers");
}

fn check_direct(input: &[u8]) -> Result<usize, ReadError> {
    let mut reader = RecordReader::new(input);
    let records = std::iter::from_fn(|| reader.read_record().transpose());
    check_records(input, records, false)
}

fn check_iterator(input: &[u8]) -> Result<usize, ReadError> {
    check_records(input, RecordReader::new(input), true)
}

fn record_damage(entry: &'static str, check: fn(&[u8]) -> Result<usize, ReadError>) {
    let mut cases = Cases::new(entry);
    let small = sample();
    for (name, seed) in [("four kinds", small.as_slice()), ("recording", RECORDING)] {
        let offsets = boundaries(seed);
        let starts = &offsets[..offsets.len() - 1];
        assert_eq!(check(seed).expect("intact records"), starts.len());
        cases.bytes(name, seed, &offsets, |input| {
            let _ = check(input);
        });
        let mut damaged = seed.to_vec();
        for &start in starts {
            let length = payload_length(&seed[start..]);
            for replacement in [
                0,
                u32::MAX,
                length.wrapping_sub(1),
                length + 1,
                MAX_PAYLOAD_LEN as u32,
                MAX_PAYLOAD_LEN as u32 + 1,
            ] {
                damaged[start..start + 4].copy_from_slice(&replacement.to_le_bytes());
                cases.case(format_args!("{name} length at {start} = {replacement}"), || {
                    let result = check(&damaged);
                    if replacement as usize > MAX_PAYLOAD_LEN {
                        assert!(matches!(result, Err(ReadError::PayloadTooLarge(n)) if n == replacement));
                    } else if replacement as usize > seed.len() - start - HEADER_LEN {
                        assert!(matches!(result, Err(ReadError::Truncated)));
                    }
                });
            }
            damaged[start..start + 4].copy_from_slice(&length.to_le_bytes());
        }
    }
    cases.finish();
}

#[test]
fn read_record_damage() {
    record_damage("RecordReader::read_record", check_direct);
}

#[test]
fn record_iterator_damage() {
    record_damage("RecordReader::next", check_iterator);
}

#[test]
fn kind_code_damage() {
    let known = [
        RecordKind::Meta,
        RecordKind::RecvText,
        RecordKind::RecvBinary,
        RecordKind::SentText,
    ];
    let mut cases = Cases::new("RecordKind::from_code");
    for code in u8::MIN..=u8::MAX {
        let expected = known.iter().copied().find(|kind| kind.code() == code);
        if expected.is_some() {
            assert_eq!(RecordKind::from_code(code), expected);
        } else {
            cases.case(code, || assert_eq!(RecordKind::from_code(code), expected));
        }
    }
    cases.finish();
}

#[test]
fn truncated_payload_does_not_allocate_its_declared_length() {
    struct HeaderOnly<'a> {
        bytes: &'a [u8],
        max_payload_read: usize,
    }

    impl Read for HeaderOnly<'_> {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            if self.bytes.is_empty() {
                self.max_payload_read = self.max_payload_read.max(buffer.len());
            }
            self.bytes.read(buffer)
        }
    }

    // Give the reader a complete header followed by EOF. Its documented
    // chunk limit bounds the buffer it can offer before getting any payload.
    let mut header = [0_u8; HEADER_LEN];
    header[4] = RecordKind::RecvBinary.code();
    header[..4].copy_from_slice(&(128 * 1024_u32).to_le_bytes());
    let mut source = HeaderOnly {
        bytes: &header,
        max_payload_read: 0,
    };
    let result = RecordReader::new(&mut source).read_record();
    assert!(matches!(result, Err(ReadError::Truncated)));
    assert!(
        (1..=8 * 1024).contains(&source.max_payload_read),
        "requested a buffer of {} bytes at payload EOF",
        source.max_payload_read
    );
}
