use super::*;
use OrderState::{Open, PartiallyFilled, PendingCancel, PendingModify, PendingNew};

const ACCEPTED: OrderEventKind = OrderEventKind::Accepted { oid: OrderId(11) };
const MODIFY_REJECTED: OrderEventKind = OrderEventKind::ModifyRejected {
    reason: RejectReason::WouldCross,
};
const CANCEL_REJECTED: OrderEventKind = OrderEventKind::CancelRejected {
    reason: RejectReason::UnknownOrder,
};

fn modify(id: ClientOrderId, price: &str) -> OrderAction {
    OrderAction::Modify {
        cloid: id,
        instrument: BTC,
        px: px(price),
        qty: qty("1"),
    }
}

fn modified(price: &str) -> OrderEventKind {
    OrderEventKind::Modified {
        px: px(price),
        qty: qty("1"),
    }
}

fn cancel(id: ClientOrderId) -> OrderAction {
    OrderAction::Cancel {
        cloid: id,
        instrument: BTC,
    }
}

#[track_caller]
fn assert_state(orders: &OpenOrders, id: ClientOrderId, expected: OrderState) {
    let actual = state(orders, id);
    assert_eq!(actual, expected);
    assert_eq!(
        actual.is_pending(),
        matches!(expected, PendingNew | PendingModify | PendingCancel)
    );
}

#[track_caller]
fn report_and_expect(
    orders: &mut OpenOrders,
    id: ClientOrderId,
    event: OrderEventKind,
    expected: OrderState,
) {
    report(orders, id, event);
    assert_state(orders, id, expected);
}

fn open_order(orders: &mut OpenOrders) -> ClientOrderId {
    let id = place(orders, 0, BTC);
    report_and_expect(orders, id, ACCEPTED, Open);
    id
}

#[test]
fn each_modify_report_answers_one_request() {
    for (first, second, price_after_first, final_price) in [
        (modified("101"), MODIFY_REJECTED, "101", "101"),
        (MODIFY_REJECTED, modified("102"), "100", "102"),
    ] {
        let mut orders = OpenOrders::default();
        let id = open_order(&mut orders);
        orders.apply_action(&modify(id, "101"));
        orders.apply_action(&modify(id, "102"));
        assert_state(&orders, id, PendingModify);

        report_and_expect(&mut orders, id, fill("0.5"), PendingModify);
        report_and_expect(&mut orders, id, first, PendingModify);
        assert_eq!(orders.get(id).unwrap().px, px(price_after_first));
        report_and_expect(&mut orders, id, second, PartiallyFilled);
        assert_eq!(orders.get(id).unwrap().px, px(final_price));
    }
}

#[test]
fn modify_during_cancel_preserves_pending_cancel() {
    let mut orders = OpenOrders::default();
    let id = open_order(&mut orders);
    orders.apply_action(&cancel(id));
    orders.apply_action(&modify(id, "101"));
    assert_state(&orders, id, PendingCancel);

    report_and_expect(&mut orders, id, fill("0.5"), PendingCancel);
    report_and_expect(&mut orders, id, modified("101"), PendingCancel);
    report_and_expect(&mut orders, id, CANCEL_REJECTED, PartiallyFilled);
}

#[test]
fn rejected_cancel_reveals_outstanding_modify() {
    let mut orders = OpenOrders::default();
    let id = open_order(&mut orders);
    orders.apply_action(&modify(id, "101"));
    orders.apply_action(&cancel(id));
    assert_state(&orders, id, PendingCancel);

    report_and_expect(&mut orders, id, fill("0.5"), PendingCancel);
    report_and_expect(&mut orders, id, CANCEL_REJECTED, PendingModify);
    report_and_expect(&mut orders, id, modified("101"), PartiallyFilled);
}

#[test]
fn place_and_modify_remain_pending_until_both_reports_arrive() {
    for (first, pending, second) in [
        (ACCEPTED, PendingModify, MODIFY_REJECTED),
        (MODIFY_REJECTED, PendingNew, ACCEPTED),
    ] {
        let mut orders = OpenOrders::default();
        let id = place(&mut orders, 0, BTC);
        orders.apply_action(&modify(id, "101"));
        assert_state(&orders, id, PendingModify);

        report_and_expect(&mut orders, id, fill("0.5"), PendingModify);
        report_and_expect(&mut orders, id, first, pending);
        report_and_expect(&mut orders, id, second, PartiallyFilled);
    }
}

#[test]
fn cancel_all_stays_pending_after_the_modify_report() {
    let mut orders = OpenOrders::default();
    let id = open_order(&mut orders);
    orders.apply_action(&modify(id, "101"));
    orders.apply_action(&OrderAction::CancelAll {
        instrument: Some(BTC),
    });
    assert_state(&orders, id, PendingCancel);
    report_and_expect(&mut orders, id, fill("0.5"), PendingCancel);
    report_and_expect(&mut orders, id, modified("101"), PendingCancel);
    report(
        &mut orders,
        id,
        OrderEventKind::Canceled {
            reason: CancelReason::Requested,
        },
    );
    assert!(orders.get(id).is_none());
}

#[test]
fn each_cancel_rejection_answers_one_request() {
    let mut orders = OpenOrders::default();
    let id = open_order(&mut orders);
    orders.apply_action(&cancel(id));
    orders.apply_action(&cancel(id));

    report_and_expect(&mut orders, id, fill("0.5"), PendingCancel);
    report_and_expect(&mut orders, id, CANCEL_REJECTED, PendingCancel);
    report_and_expect(&mut orders, id, CANCEL_REJECTED, PartiallyFilled);
}
