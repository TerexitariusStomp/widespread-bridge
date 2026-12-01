// widespread-testmint — test-only mock of the AKK ledger's mintForMarket
// surface. Stands in for the game canister in pocket-ic e2e: gated to a
// configured market principal (setGate), records every payload, returns
// {"ok":true,"minted":amount}. Not a production canister.

#![allow(non_snake_case)]

use candid::Principal;
use ic_cdk::api::msg_caller;
use ic_cdk::{query, update};
use std::cell::RefCell;

thread_local! {
    static LOG: RefCell<Vec<String>> = const { RefCell::new(vec![]) };
    static GATE: RefCell<String> = const { RefCell::new(String::new()) };
}

/// Bind the only caller allowed to mint (the market canister's id).
#[update]
fn setGate(market: String) -> bool {
    GATE.with(|g| *g.borrow_mut() = market);
    true
}

#[update]
fn mintForMarket(payload: String) -> String {
    let g = GATE.with(|g| g.borrow().clone());
    if !g.is_empty() {
        assert_eq!(msg_caller(), Principal::from_text(&g).unwrap(),
            "mintForMarket: not the market canister");
    }
    LOG.with(|l| l.borrow_mut().push(payload.clone()));
    let v: serde_json::Value = serde_json::from_str(&payload)
        .unwrap_or(serde_json::json!({}));
    let amt = v.get("amountWei").and_then(|x| x.as_str()).unwrap_or("0");
    format!("{{\"ok\":true,\"minted\":\"{amt}\"}}")
}

/// Every payload mintForMarket received, in order.
#[query]
fn mintLog() -> Vec<String> { LOG.with(|l| l.borrow().clone()) }
