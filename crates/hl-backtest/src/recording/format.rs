//! Private, receipt-ordered rows for a single coin.

use std::io::{self, BufReader, Read};

use hl_codec::rawlog::{MAX_PAYLOAD_LEN, Record};
use hl_run::recording::{DecodeCounts, RecordConverter, RecordInput};
use hl_types::{
    Bbo, L2Diff, L2Snapshot, Level, MarketEvent, MarketEventKind, Px, Qty, Side, Timestamp, Trade,
    TradeId,
};

const END: u8 = 0;
const META: u8 = 1;
const FAILED_L2: u8 = 2;
const BBO: u8 = 3;
const SNAPSHOT: u8 = 4;
const DIFF: u8 = 5;
const TRADE: u8 = 6;

fn level(output: &mut Vec<u8>, value: Level) {
    output.extend(value.px.as_e8().to_le_bytes());
    output.extend(value.qty.as_e8().to_le_bytes());
    output.extend(value.orders.to_le_bytes());
}

fn levels(output: &mut Vec<u8>, values: &[Level]) {
    output.extend((values.len() as u32).to_le_bytes());
    for &value in values {
        level(output, value);
    }
}

fn receipt(output: &mut Vec<u8>, index: u64, record: &Record) {
    output.extend(index.to_le_bytes());
    output.extend(record.recv_wall_ns.to_le_bytes());
    output.extend(record.recv_mono_ns.to_le_bytes());
}

pub(super) fn append(output: &mut Vec<u8>, index: u64, record: &Record, input: RecordInput<'_>) {
    receipt(output, index, record);
    match input {
        RecordInput::Metadata(event) => {
            output.push(META);
            output.extend((event.len() as u32).to_le_bytes());
            output.extend(event.as_bytes());
        }
        RecordInput::FailedL2 => output.push(FAILED_L2),
        RecordInput::Market(exchange, kind) => {
            let mut market = |tag| {
                output.push(tag);
                output.extend(exchange.as_nanos().to_le_bytes());
            };
            match kind {
                MarketEventKind::Bbo(quote) => {
                    market(BBO);
                    for side in [quote.bid, quote.ask] {
                        output.push(u8::from(side.is_some()));
                        if let Some(value) = side {
                            level(output, value);
                        }
                    }
                }
                MarketEventKind::L2Snapshot(book) => {
                    market(SNAPSHOT);
                    levels(output, &book.bids);
                    levels(output, &book.asks);
                }
                MarketEventKind::L2Diff(diff) => {
                    market(DIFF);
                    for positions in [&diff.remove_bids, &diff.remove_asks] {
                        output.extend((positions.len() as u32).to_le_bytes());
                        for position in positions {
                            output.extend(position.to_le_bytes());
                        }
                    }
                    levels(output, &diff.set_bids);
                    levels(output, &diff.set_asks);
                }
                MarketEventKind::Trade(trade) => {
                    market(TRADE);
                    output.extend(trade.tid.0.to_le_bytes());
                    output.extend(trade.px.as_e8().to_le_bytes());
                    output.extend(trade.qty.as_e8().to_le_bytes());
                    output.push(u8::from(trade.aggressor == Side::Buy));
                }
                MarketEventKind::FeedGap => unreachable!("only the converter emits gaps"),
            }
        }
    }
}

pub(super) fn finish(
    mut output: Vec<u8>,
    mut rows: Vec<u8>,
    index: u64,
    last: &Record,
    counts: DecodeCounts,
) -> io::Result<Vec<u8>> {
    receipt(&mut rows, index, last);
    rows.push(END);
    rows.extend(counts.errors.to_le_bytes());
    rows.extend(counts.rounded.to_le_bytes());
    zstd::stream::copy_encode(rows.as_slice(), &mut output, 1)?;
    output.extend(fnv1a(&output).to_le_bytes());
    Ok(output)
}

fn fnv1a(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
        (hash ^ u64::from(*byte)).wrapping_mul(0x100_0000_01b3)
    })
}

pub(super) fn checked(bytes: &[u8]) -> io::Result<&[u8]> {
    if let Some((content, stored)) = bytes.split_last_chunk::<8>()
        && fnv1a(content) == u64::from_le_bytes(*stored)
    {
        return Ok(content);
    }
    Err(io::Error::other("decoded file checksum mismatch"))
}

struct Reader<Input>(Input);

impl<Input: Read> Reader<Input> {
    fn bytes<const SIZE: usize>(&mut self) -> io::Result<[u8; SIZE]> {
        let mut data = [0; SIZE];
        self.0.read_exact(&mut data)?;
        Ok(data)
    }

    fn flag(&mut self) -> io::Result<bool> {
        match self.bytes()? {
            [0] => Ok(false),
            [1] => Ok(true),
            _ => Err(io::Error::other("invalid decoded flag")),
        }
    }

    fn length(&mut self) -> io::Result<usize> {
        let count = u32::from_le_bytes(self.bytes()?) as usize;
        if count > MAX_PAYLOAD_LEN {
            return Err(io::Error::other("invalid decoded length"));
        }
        Ok(count)
    }

    fn level(&mut self) -> io::Result<Level> {
        Ok(Level {
            px: Px::from_e8(i64::from_le_bytes(self.bytes()?)),
            qty: Qty::from_e8(i64::from_le_bytes(self.bytes()?)),
            orders: u32::from_le_bytes(self.bytes()?),
        })
    }

    fn levels(&mut self) -> io::Result<Vec<Level>> {
        let mut values = Vec::new();
        for _ in 0..self.length()? {
            values.push(self.level()?);
        }
        Ok(values)
    }

    fn positions(&mut self) -> io::Result<Vec<u32>> {
        let mut values = Vec::new();
        for _ in 0..self.length()? {
            values.push(u32::from_le_bytes(self.bytes()?));
        }
        Ok(values)
    }

    fn market(&mut self, tag: u8) -> io::Result<MarketEventKind> {
        Ok(match tag {
            BBO => MarketEventKind::Bbo(Bbo {
                bid: self.flag()?.then(|| self.level()).transpose()?,
                ask: self.flag()?.then(|| self.level()).transpose()?,
            }),
            SNAPSHOT => MarketEventKind::L2Snapshot(L2Snapshot {
                bids: self.levels()?,
                asks: self.levels()?,
            }),
            DIFF => MarketEventKind::L2Diff(L2Diff {
                remove_bids: self.positions()?,
                remove_asks: self.positions()?,
                set_bids: self.levels()?,
                set_asks: self.levels()?,
            }),
            TRADE => MarketEventKind::Trade(Trade {
                tid: TradeId(u64::from_le_bytes(self.bytes()?)),
                px: Px::from_e8(i64::from_le_bytes(self.bytes()?)),
                qty: Qty::from_e8(i64::from_le_bytes(self.bytes()?)),
                aggressor: if self.flag()? { Side::Buy } else { Side::Sell },
            }),
            _ => return Err(io::Error::other("invalid decoded row tag")),
        })
    }
}

pub(super) fn convert(
    bytes: &[u8],
    converter: &mut RecordConverter<'_>,
    events: &mut Vec<MarketEvent>,
) -> io::Result<()> {
    let mut stream = zstd::stream::read::Decoder::with_buffer(bytes)?;
    stream.window_log_max(23)?;
    let mut rows = Reader(BufReader::new(stream));
    let mut previous = 0;
    loop {
        let index = u64::from_le_bytes(rows.bytes()?);
        let wall = i64::from_le_bytes(rows.bytes()?);
        let mono = u64::from_le_bytes(rows.bytes()?);
        let [tag] = rows.bytes()?;
        if index < previous || index == u64::MAX || (index == 0 && tag != END) {
            return Err(io::Error::other("invalid decoded record index"));
        }
        previous = index;
        converter
            .begin_record(index, wall, mono)
            .map_err(io::Error::other)?;
        let metadata;
        let input = match tag {
            END => {
                let counts = DecodeCounts {
                    errors: u64::from_le_bytes(rows.bytes()?),
                    rounded: u64::from_le_bytes(rows.bytes()?),
                };
                if counts.errors > index
                    || counts.rounded
                        > (index - counts.errors).saturating_mul(MAX_PAYLOAD_LEN as u64)
                    || rows.0.read(&mut [0])? != 0
                {
                    return Err(io::Error::other("invalid decoded file totals"));
                }
                return converter
                    .add_decode_counts(counts)
                    .map_err(io::Error::other);
            }
            META => {
                let mut data = vec![0; rows.length()?];
                rows.0.read_exact(&mut data)?;
                metadata = String::from_utf8(data).map_err(io::Error::other)?;
                RecordInput::Metadata(&metadata)
            }
            FAILED_L2 => RecordInput::FailedL2,
            _ => {
                let exchange = Timestamp::from_nanos(i64::from_le_bytes(rows.bytes()?));
                RecordInput::Market(exchange, rows.market(tag)?)
            }
        };
        converter.apply(input, events);
    }
}

#[test]
fn invalid_lengths_and_totals_are_rejected_even_inside_an_intact_stream() {
    use hl_codec::hyperliquid::Network;
    for tag in [META, SNAPSHOT, DIFF, END] {
        let mut rows = 1_u64.to_le_bytes().to_vec();
        rows.extend([0; 16]);
        rows.push(tag);
        if matches!(tag, SNAPSHOT | DIFF) {
            rows.extend([0; 8]);
        }
        rows.extend([0xff; 16]);
        let compressed = zstd::stream::encode_all(&rows[..], 1).unwrap();
        let mut converter = RecordConverter::new(Network::Mainnet, "SYNTH");
        let mut events = Vec::new();
        converter
            .file_start(0, 0, None, false, &mut events)
            .unwrap();
        let error = convert(&compressed, &mut converter, &mut events).unwrap_err();
        assert!(error.to_string().starts_with("invalid decoded"), "{error}");
        assert!(events.is_empty());
    }
}
