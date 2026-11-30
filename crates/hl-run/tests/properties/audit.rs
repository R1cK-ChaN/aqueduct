use std::collections::{BTreeMap, VecDeque};
use std::slice::Iter;

use hl_run::ReplayTrace;
use hl_run::pnl::{PnlSummary, summarize};
use hl_types::{
    Bbo, Event, MarketEvent, MarketEventKind, OrderAction, OrderEventKind, Px, Qty, Side,
    Timestamp, Usd,
};
use serde_json::{Value, json};

use crate::account::{Account, Entry, Step};
use crate::corpus::Counts;
use crate::market::{Callback, SYNTH};
use crate::{Fixture, ROWS, VARIANTS, number};

fn text<'a>(row: &'a Value, field: &str) -> &'a str {
    row[field].as_str().expect("session string")
}

fn raw(row: &Value, field: &str) -> i64 {
    text(row, field)
        .parse::<Usd>()
        .expect("exact session decimal")
        .as_e8()
}

fn next<'a>(work: &mut Iter<'a, Value>, kind: &str, time: Timestamp) -> &'a Value {
    let row = work.next().expect("missing callback row");
    assert_eq!(row["kind"], kind, "callback row order");
    assert_eq!(
        number(row, "ts_local_ns"),
        time.as_nanos(),
        "callback row time"
    );
    row
}

fn callbacks(input: &Fixture, rows: &[Value], log: &[Callback], trace: &ReplayTrace) {
    let mut work = rows.iter();
    let mut markets = input.market[..input.admitted].iter().zip(&input.origins);
    let mut reports = trace.order_events.iter();
    let mut actions = trace.actions.iter().copied();
    let mut timers = BTreeMap::new();
    let mut registration = 0_u64;
    let mut previous = None;
    for callback in log {
        let time = callback.event.ts_local();
        // RFC 0008 D3 and D7: market inputs in receipt order, then reports,
        // then registered timers at each timestamp through the inclusive stop.
        let priority = match &callback.event {
            Event::Market(event) => {
                let (expected, origin) = markets.next().expect("extra market callback");
                assert_eq!(event, expected, "market receipt order");
                if let Some(cause) = origin.gap_cause {
                    let gap = next(&mut work, "gap", time);
                    assert_eq!(gap["cause"], cause.as_str(), "gap cause");
                    assert_eq!(
                        number(&gap["raw"], "record_index"),
                        origin.position.record_index as i64,
                        "gap origin"
                    );
                }
                0
            }
            Event::Order(report) => {
                assert_eq!(reports.next(), Some(report), "delivered trace report");
                let row = next(&mut work, "report", time);
                let kind = match report.kind {
                    OrderEventKind::Accepted { .. } => "accepted",
                    OrderEventKind::Rejected { .. } => "rejected",
                    OrderEventKind::Filled(_) => "filled",
                    OrderEventKind::Canceled { .. } => "canceled",
                    OrderEventKind::Modified { .. } => "modified",
                    OrderEventKind::ModifyRejected { .. } => "modify_rejected",
                    OrderEventKind::CancelRejected { .. } => "cancel_rejected",
                };
                assert_eq!(row["variant"], kind, "callback report variant");
                assert_eq!(
                    row["cloid"],
                    report.cloid.to_string(),
                    "callback report identity"
                );
                assert_eq!(
                    number(row, "ts_exch_ns"),
                    report.ts_exch.as_nanos(),
                    "report exchange time"
                );
                1
            }
            Event::Timer(timer) => {
                let row = next(&mut work, "timer_fired", time);
                assert_eq!(
                    number(row, "timer_id") as u64,
                    timer.id.0,
                    "fired timer identity"
                );
                let ((due, _), id) = timers.pop_first().expect("timer must have been requested");
                assert_eq!(
                    (time, timer.id),
                    (due, id),
                    "timer deadline and registration order"
                );
                2
            }
        };
        assert!(time <= input.stop, "callback after inclusive stop");
        assert!(
            previous.is_none_or(|previous| previous <= (time, priority)),
            "callback priority at a tied timestamp"
        );
        previous = Some((time, priority));
        // docs/session-file.md, "Encoding and ordering": each delivered row
        // precedes its own callback's order actions and then its timer requests.
        for action in &callback.actions {
            assert_eq!(
                actions.next(),
                Some((time, *action)),
                "submitted trace action"
            );
            let row = next(&mut work, "action", time);
            let (variant, id) = match action {
                OrderAction::Place { cloid, .. } => ("place", Some(cloid)),
                OrderAction::Modify { cloid, .. } => ("modify", Some(cloid)),
                OrderAction::Cancel { cloid, .. } => ("cancel", Some(cloid)),
                OrderAction::CancelAll { .. } => ("cancel_all", None),
            };
            assert_eq!(row["variant"], variant, "callback action order");
            if let Some(id) = id {
                assert_eq!(row["cloid"], id.to_string(), "callback action identity");
            }
        }
        for request in &callback.timers {
            let row = next(&mut work, "timer_set", time);
            assert_eq!(
                (
                    number(row, "timer_id") as u64,
                    number(row, "deadline_ns"),
                    number(row, "registration_order") as u64
                ),
                (request.id.0, request.at.as_nanos(), registration),
                "timer request order"
            );
            timers.insert((request.at.max(time), registration), request.id);
            registration += 1;
        }
    }
    assert!(work.next().is_none(), "extra callback row");
    assert!(markets.next().is_none(), "missing market callback");
    assert!(reports.next().is_none(), "missing report callback");
    assert!(actions.next().is_none(), "extra trace action");
    assert!(
        timers.keys().all(|(due, _)| *due > input.stop),
        "timer missing through inclusive stop"
    );
    assert_eq!(
        timers.len(),
        trace.pending_at_end.timers,
        "outstanding timers"
    );
}

#[derive(Debug, PartialEq)]
enum Status<'a> {
    Submitted,
    Open(&'a str),
    Closed,
}

fn order_history(rows: &[Value], latency_ns: i64) {
    let mut orders = BTreeMap::new();
    let mut requests: BTreeMap<&str, VecDeque<&Value>> = BTreeMap::new();
    // RFC 0008 D2, "Report delivery": a place outcome precedes fills,
    // modifications and cancellations. Only a live remainder can be filled.
    for row in rows {
        // RFC 0008 D2: outcomes use submission order and effect time. A
        // cancel-all may produce no outcome for a particular order.
        if row["kind"] == "action" {
            if row["variant"] == "cancel_all" {
                for queue in requests.values_mut() {
                    queue.push_back(row);
                }
            } else {
                requests
                    .entry(text(row, "cloid"))
                    .or_default()
                    .push_back(row);
            }
        } else if row["kind"] == "report" && row["variant"] != "filled" {
            let queue = requests
                .get_mut(text(row, "cloid"))
                .expect("report for submitted order");
            let effect = number(row, "ts_exch_ns");
            let due = |action: &Value| number(action, "ts_local_ns") + latency_ns;
            while queue.front().is_some_and(|action| {
                action["variant"] == "cancel_all"
                    && (row["variant"] != "canceled" || due(action) != effect)
            }) {
                queue.pop_front();
            }
            let request = queue.pop_front().expect("outcome without a request");
            let pair = (text(request, "variant"), text(row, "variant"));
            assert!(
                matches!(
                    pair,
                    ("place", "accepted" | "rejected")
                        | ("modify", "modified" | "modify_rejected")
                        | ("cancel", "canceled" | "cancel_rejected")
                        | ("cancel_all", "canceled")
                ),
                "per-order request order"
            );
            assert_eq!(effect, due(request), "order outcome effect time");
            if row["variant"] == "modified" {
                assert_eq!(
                    (&row["px"], &row["qty"]),
                    (&request["px"], &request["qty"]),
                    "modified order version"
                );
            }
        }
        match text(row, "kind") {
            "action" if row["variant"] == "place" => {
                assert!(
                    orders
                        .insert(
                            text(row, "cloid"),
                            (
                                Status::Submitted,
                                raw(row, "qty"),
                                text(row, "side"),
                                raw(row, "px")
                            )
                        )
                        .is_none(),
                    "reused order ID"
                );
            }
            "report" => {
                let (status, remaining, side, price) = orders
                    .get_mut(text(row, "cloid"))
                    .expect("report without placement");
                match text(row, "variant") {
                    "accepted" | "rejected" => {
                        assert_eq!(*status, Status::Submitted, "duplicate placement outcome");
                        *status = if row["variant"] == "accepted" {
                            Status::Open(text(row, "oid"))
                        } else {
                            Status::Closed
                        };
                    }
                    "modified" | "canceled" | "filled" => {
                        let Status::Open(oid) = status else {
                            panic!("report requires an accepted live order")
                        };
                        match text(row, "variant") {
                            "filled" => {
                                assert_eq!(row["oid"], *oid, "fill order ID");
                                assert_eq!(
                                    (text(row, "side"), raw(row, "px")),
                                    (*side, *price),
                                    "fill order version"
                                );
                                let filled = raw(row, "qty");
                                assert!(
                                    filled > 0 && filled <= *remaining,
                                    "fill exceeds live remainder"
                                );
                                *remaining -= filled;
                                if *remaining == 0 {
                                    *status = Status::Closed;
                                }
                            }
                            "modified" => {
                                *price = raw(row, "px");
                                *remaining = raw(row, "qty");
                            }
                            _ => *status = Status::Closed,
                        }
                    }
                    "modify_rejected" | "cancel_rejected" => assert_ne!(
                        *status,
                        Status::Submitted,
                        "rejection before placement outcome"
                    ),
                    _ => panic!("unrecognized report"),
                }
            }
            _ => {}
        }
    }
}

pub fn rows(
    input: &Fixture,
    rows: &[Value],
    log: &[Callback],
    trace: &ReplayTrace,
    counts: &mut Counts,
) {
    let work = &rows[1..rows.len() - 1];
    // RFC 0008 D6 and docs/session-file.md, "Encoding and ordering":
    // all work kinds share consecutive canonical sequence strings from zero.
    assert_eq!(rows[0]["kind"], "start", "first row");
    assert_eq!(rows.last().expect("last row")["kind"], "end", "last row");
    for (seq, row) in work.iter().enumerate() {
        assert_eq!(row["seq"], seq.to_string(), "shared sequence");
    }
    order_history(work, input.config.order_latency.as_nanos() as i64);
    callbacks(input, work, log, trace);
    for row in rows {
        counts.hit(
            ROWS.iter()
                .copied()
                .find(|kind| row["kind"] == *kind)
                .expect("known row kind"),
        );
        if row.get("variant").is_some() {
            counts.hit(
                VARIANTS
                    .iter()
                    .copied()
                    .find(|kind| row["variant"] == *kind)
                    .expect("known action or report"),
            );
        }
    }
    for event in &input.market[..input.admitted] {
        counts.hit(match event.kind {
            MarketEventKind::Bbo(_) => "bbo",
            MarketEventKind::Trade(_) => "trade",
            MarketEventKind::FeedGap => "feed_gap",
            _ => unreachable!("generated market input"),
        });
    }
}

pub fn account(
    market: &[MarketEvent],
    rows: &[Value],
    footer: &Value,
    actual: PnlSummary,
    counts: &mut Counts,
) {
    // RFC 0008 D6: build the timeline from encoded delivered fills and
    // admitted two-sided uncrossed BBOs. Each time bucket keeps receipt
    // order within each kind and applies all marks before any fill.
    let mut timeline: BTreeMap<i64, (Vec<Entry>, Vec<Entry>)> = BTreeMap::new();
    let mut checked_midpoint = false;
    for event in market {
        if let MarketEventKind::Bbo(Bbo {
            bid: Some(bid),
            ask: Some(ask),
        }) = &event.kind
            && bid.px < ask.px
        {
            let sum = i128::from(bid.px.as_e8()) + i128::from(ask.px.as_e8());
            assert_eq!(sum % 2, 0, "generated exact midpoint");
            timeline
                .entry(event.ts_exch.as_nanos())
                .or_default()
                .0
                .push(Entry::Mark((sum / 2) as i64));
            if !checked_midpoint {
                // docs/usage.md, "Run a recording backtest": moving the ask
                // one quantum makes this midpoint unrepresentable.
                let mut odd = event.clone();
                odd.kind = MarketEventKind::Bbo(Bbo {
                    bid: Some(*bid),
                    ask: Some(hl_types::Level {
                        px: Px::from_e8(ask.px.as_e8() + 1),
                        ..*ask
                    }),
                });
                assert!(
                    summarize(SYNTH, &[odd], &[])
                        .is_err_and(|error| error.starts_with("inexact midpoint")),
                    "inexact midpoint accepted or misclassified"
                );
                checked_midpoint = true;
                counts.hit("inexact midpoint");
            }
        }
    }
    for row in rows
        .iter()
        .filter(|row| row["kind"] == "report" && row["variant"] == "filled")
    {
        let side = match text(row, "side") {
            "buy" => {
                counts.hit("buy fill");
                Side::Buy
            }
            "sell" => {
                counts.hit("sell fill");
                Side::Sell
            }
            _ => panic!("unknown fill side"),
        };
        timeline
            .entry(number(row, "ts_exch_ns"))
            .or_default()
            .1
            .push(Entry::Fill {
                side,
                price: raw(row, "px"),
                size: raw(row, "qty"),
                fee: raw(row, "fee"),
            });
    }
    let mut model = Account::default();
    for (time, (marks, fills)) in timeline {
        for entry in marks.into_iter().chain(fills) {
            model = model
                .after(Step { time, entry })
                .expect("representable generated account");
        }
    }
    let (gross, net) = model.profit().expect("defined final profit");
    if model.mark.is_none() {
        counts.hit("stop before first mark");
    }
    let expected = PnlSummary {
        cash: Usd::from_e8(model.cash),
        position: Qty::from_e8(model.position),
        mark_px: model.mark.map(|(px, _)| Px::from_e8(px)),
        mark_ts_exch: model.mark.map(|(_, time)| Timestamp::from_nanos(time)),
        notional: Usd::from_e8(model.notional),
        fees: Usd::from_e8(model.fees),
        gross: Usd::from_e8(gross),
        net: Usd::from_e8(net),
        max_abs_position: Qty::from_e8(
            i64::try_from(model.max_abs_position).expect("representable peak"),
        ),
        min_net: Usd::from_e8(model.min_net),
        min_net_ts_exch: model.min_time.map(Timestamp::from_nanos),
    };
    assert_eq!(actual, expected, "trace account from session fills");
    // docs/session-file.md, "end": the encoded account also names the
    // exclusion and uses exchange nanoseconds and exact decimal strings.
    assert_eq!(
        footer["pnl"],
        json!({
            "excluded": ["funding"], "cash": expected.cash.to_string(), "position": expected.position.to_string(),
            "mark_px": expected.mark_px.map(|px| px.to_string()), "mark_ts_exch_ns": model.mark.map(|(_, time)| time.to_string()),
            "notional": expected.notional.to_string(), "fees": expected.fees.to_string(), "gross": expected.gross.to_string(),
            "net": expected.net.to_string(), "max_abs_position": expected.max_abs_position.to_string(),
            "min_net": expected.min_net.to_string(), "min_net_ts_exch_ns": model.min_time.map(|time| time.to_string()),
        }),
        "session footer account"
    );
}
