//! Integration tests for the REST handlers.
//!
//! Each test builds an `AppState`, seeds it (wallets / positions) through the
//! public `risk` handle, then drives a real HTTP request through the router via
//! `oneshot`. Assertions are on the HTTP response and on observable state
//! (locked funds in the risk engine, resting orders in the book).
//!
//! The handlers are `todo!()` until you implement them — these are the red
//! state to make green.

use axum::body::{to_bytes, Body};
use axum::http::{Request, StatusCode};
use rust_decimal::Decimal;
use rust_decimal_macros::dec;
use serde_json::{json, Value};
use tower::ServiceExt; // brings `.oneshot()` onto the Router
use uuid::Uuid;

use crate::app;
use crate::auth;
use crate::state::AppState;

use futures_util::StreamExt; // brings `.next()` onto the ws stream
use matching_engine::{Order, OrderBook, OrderType, Side};

// --- helpers ---

fn seed_wallet(state: &AppState, user_id: Uuid, cash: Decimal) {
    state.risk.lock().unwrap().add_wallet(user_id, cash);
}

fn seed_position(state: &AppState, user_id: Uuid, symbol: &str, qty: Decimal) {
    state
        .risk
        .lock()
        .unwrap()
        .add_position(user_id, symbol.to_string(), qty)
        .unwrap();
}

/// POST /orders authenticated as `user` (a real token, minted like a client would).
fn post_order(user: Uuid, body: Value) -> Request<Body> {
    Request::builder()
        .method("POST")
        .uri("/orders")
        .header("content-type", "application/json")
        .header("authorization", format!("Bearer {}", auth::issue_token(user)))
        .body(Body::from(serde_json::to_vec(&body).unwrap()))
        .unwrap()
}

fn delete_order(user: Uuid, id: Uuid) -> Request<Body> {
    Request::builder()
        .method("DELETE")
        .uri(format!("/orders/{id}"))
        .header("authorization", format!("Bearer {}", auth::issue_token(user)))
        .body(Body::empty())
        .unwrap()
}

/// Drive a request through a fresh router sharing `state`'s Arcs.
async fn call(state: &AppState, req: Request<Body>) -> (StatusCode, Value) {
    let resp = app(state.clone()).oneshot(req).await.unwrap();
    let status = resp.status();
    let bytes = to_bytes(resp.into_body(), usize::MAX).await.unwrap();
    let json = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, json)
}

fn limit_buy(price: &str, qty: &str) -> Value {
    json!({
        "symbol": "AAPL",
        "side": "buy",
        "order_type": "limit",
        "price": price,
        "quantity": qty,
    })
}

fn limit_sell(price: &str, qty: &str) -> Value {
    json!({
        "symbol": "AAPL",
        "side": "sell",
        "order_type": "limit",
        "price": price,
        "quantity": qty,
    })
}

// --- place_order ---

#[tokio::test]
async fn place_buy_with_funds_returns_202_and_order_id() {
    let state = AppState::new();
    let user = Uuid::new_v4();
    seed_wallet(&state, user, dec!(1000));

    let (status, body) = call(&state, post_order(user, limit_buy("100", "5"))).await;

    assert_eq!(status, StatusCode::ACCEPTED);
    assert!(
        body.get("order_id").is_some(),
        "response should carry an order_id"
    );
}

#[tokio::test]
async fn place_buy_insufficient_funds_returns_400() {
    let state = AppState::new();
    let user = Uuid::new_v4();
    seed_wallet(&state, user, dec!(100)); // needs 500

    let (status, _) = call(&state, post_order(user, limit_buy("100", "5"))).await;

    assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn place_invalid_side_returns_422() {
    let state = AppState::new();
    let user = Uuid::new_v4();
    seed_wallet(&state, user, dec!(1000));

    let bad = json!({
        "symbol": "AAPL", "side": "sideways",
        "order_type": "limit", "price": "100", "quantity": "5",
    });
    let (status, _) = call(&state, post_order(user, bad)).await;

    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
}

#[tokio::test]
async fn place_buy_locks_funds() {
    let state = AppState::new();
    let user = Uuid::new_v4();
    seed_wallet(&state, user, dec!(1000));

    call(&state, post_order(user, limit_buy("100", "5"))).await; // locks 500

    let risk = state.risk.lock().unwrap();
    let wallet = risk.wallet(user).unwrap();
    assert_eq!(wallet.cash_available, dec!(500));
    assert_eq!(wallet.cash_locked, dec!(500));
}

#[tokio::test]
async fn crossing_orders_match_and_clear_book() {
    let state = AppState::new();
    let seller = Uuid::new_v4();
    let buyer = Uuid::new_v4();
    seed_wallet(&state, seller, dec!(0));
    seed_position(&state, seller, "AAPL", dec!(10));
    seed_wallet(&state, buyer, dec!(2000));

    // resting sell, then a fully-crossing buy
    call(&state, post_order(seller, limit_sell("100", "10"))).await;
    call(&state, post_order(buyer, limit_buy("100", "10"))).await;

    let books = state.books.lock().unwrap();
    let book = books.get("AAPL").expect("book should exist after trading");
    assert_eq!(book.best_ask(), None, "ask should be fully consumed");
    assert_eq!(
        book.best_bid(),
        None,
        "buy should fully fill, leaving nothing resting"
    );
}

#[tokio::test]
async fn crossing_settles_both_wallets_and_removes_maker() {
    let state = AppState::new();
    let seller = Uuid::new_v4();
    let buyer = Uuid::new_v4();
    seed_wallet(&state, seller, dec!(0));
    seed_position(&state, seller, "AAPL", dec!(10));
    seed_wallet(&state, buyer, dec!(2000));

    // resting sell @ 100, then a fully-crossing buy @ 100
    let (_, sell_body) = call(&state, post_order(seller, limit_sell("100", "10"))).await;
    let sell_id = Uuid::parse_str(sell_body["order_id"].as_str().unwrap()).unwrap();
    call(&state, post_order(buyer, limit_buy("100", "10"))).await;

    let risk = state.risk.lock().unwrap();

    // Seller: stock left the wallet, earned trade_price * qty = 1000.
    let s = risk.wallet(seller).unwrap();
    assert_eq!(s.cash_available, dec!(1000));
    assert_eq!(s.cash_locked, dec!(0));
    let s_pos = s.positions.get("AAPL").unwrap();
    assert_eq!(s_pos.available, dec!(0));
    assert_eq!(s_pos.locked, dec!(0));

    // Buyer: paid 1000, no price improvement, received 10 shares.
    let b = risk.wallet(buyer).unwrap();
    assert_eq!(b.cash_available, dec!(1000));
    assert_eq!(b.cash_locked, dec!(0));
    assert_eq!(b.positions.get("AAPL").unwrap().available, dec!(10));

    // Maker fully filled -> gone from the registry (no double-release on a later cancel).
    assert!(
        !state.registry.lock().unwrap().contains_key(&sell_id),
        "fully-filled maker should be removed from the registry"
    );
}

#[tokio::test]
async fn crossing_with_price_improvement_refunds_buyer() {
    let state = AppState::new();
    let seller = Uuid::new_v4();
    let buyer = Uuid::new_v4();
    seed_wallet(&state, seller, dec!(0));
    seed_position(&state, seller, "AAPL", dec!(10));
    seed_wallet(&state, buyer, dec!(1100)); // bids high; locks 110 * 10

    // resting sell @ 100, then a buy willing to pay 110 -> trades at the maker's 100
    call(&state, post_order(seller, limit_sell("100", "10"))).await;
    call(&state, post_order(buyer, limit_buy("110", "10"))).await;

    let risk = state.risk.lock().unwrap();

    // Seller earns the trade price (100), never the buyer's 110.
    let s = risk.wallet(seller).unwrap();
    assert_eq!(s.cash_available, dec!(1000));

    // Buyer locked 1100, spent 1000, refunded the 100 improvement to available.
    let b = risk.wallet(buyer).unwrap();
    assert_eq!(b.cash_available, dec!(100));
    assert_eq!(b.cash_locked, dec!(0));
    assert_eq!(b.positions.get("AAPL").unwrap().available, dec!(10));
}

// --- cancel_order ---

#[tokio::test]
async fn cancel_resting_order_returns_200() {
    let state = AppState::new();
    let user = Uuid::new_v4();
    seed_wallet(&state, user, dec!(1000));

    // non-crossing buy (empty book) -> rests
    let (_, body) = call(&state, post_order(user, limit_buy("50", "5"))).await;
    let id = Uuid::parse_str(body["order_id"].as_str().unwrap()).unwrap();

    let (status, _) = call(&state, delete_order(user, id)).await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test]
async fn cancel_releases_locked_funds() {
    let state = AppState::new();
    let user = Uuid::new_v4();
    seed_wallet(&state, user, dec!(1000));

    let (_, body) = call(&state, post_order(user, limit_buy("50", "5"))).await; // locks 250
    let id = Uuid::parse_str(body["order_id"].as_str().unwrap()).unwrap();

    call(&state, delete_order(user, id)).await;

    let risk = state.risk.lock().unwrap();
    let wallet = risk.wallet(user).unwrap();
    assert_eq!(wallet.cash_available, dec!(1000));
    assert_eq!(wallet.cash_locked, dec!(0));
}

#[tokio::test]
async fn cancel_unknown_order_returns_404() {
    let state = AppState::new();
    let (status, _) = call(&state, delete_order(Uuid::new_v4(), Uuid::new_v4())).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

// --- auth ---

#[tokio::test]
async fn place_order_without_token_returns_401() {
    let state = AppState::new();

    let req = Request::builder()
        .method("POST")
        .uri("/orders")
        .header("content-type", "application/json")
        .body(Body::from(serde_json::to_vec(&limit_buy("100", "5")).unwrap()))
        .unwrap();
    let (status, _) = call(&state, req).await;

    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn place_order_with_garbage_token_returns_401() {
    let state = AppState::new();

    let req = Request::builder()
        .method("POST")
        .uri("/orders")
        .header("content-type", "application/json")
        .header("authorization", "Bearer not.a.jwt")
        .body(Body::from(serde_json::to_vec(&limit_buy("100", "5")).unwrap()))
        .unwrap();
    let (status, _) = call(&state, req).await;

    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn token_endpoint_issues_usable_token() {
    let state = AppState::new();
    let user = Uuid::new_v4();
    seed_wallet(&state, user, dec!(1000));

    // Get a token over HTTP like a real client would...
    let req = Request::builder()
        .method("POST")
        .uri("/auth/token")
        .header("content-type", "application/json")
        .body(Body::from(
            serde_json::to_vec(&json!({ "user_id": user })).unwrap(),
        ))
        .unwrap();
    let (status, body) = call(&state, req).await;
    assert_eq!(status, StatusCode::OK);
    let token = body["token"].as_str().unwrap().to_string();

    // ...and place an order with it. The order must act on THIS user's wallet.
    let req = Request::builder()
        .method("POST")
        .uri("/orders")
        .header("content-type", "application/json")
        .header("authorization", format!("Bearer {token}"))
        .body(Body::from(serde_json::to_vec(&limit_buy("100", "5")).unwrap()))
        .unwrap();
    let (status, _) = call(&state, req).await;
    assert_eq!(status, StatusCode::ACCEPTED);

    let risk = state.risk.lock().unwrap();
    assert_eq!(risk.wallet(user).unwrap().cash_locked, dec!(500));
}

#[tokio::test]
async fn cancel_of_another_users_order_returns_404_and_releases_nothing() {
    let state = AppState::new();
    let owner = Uuid::new_v4();
    let intruder = Uuid::new_v4();
    seed_wallet(&state, owner, dec!(1000));

    let (_, body) = call(&state, post_order(owner, limit_buy("50", "5"))).await; // locks 250
    let id = Uuid::parse_str(body["order_id"].as_str().unwrap()).unwrap();

    let (status, _) = call(&state, delete_order(intruder, id)).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "foreign order must look nonexistent");

    // Order still resting, funds still locked, registry entry intact.
    let risk = state.risk.lock().unwrap();
    assert_eq!(risk.wallet(owner).unwrap().cash_locked, dec!(250));
    assert!(state.registry.lock().unwrap().contains_key(&id));
}

#[tokio::test]
async fn cancel_removes_order_from_book() {
    let state = AppState::new();
    let user = Uuid::new_v4();
    seed_wallet(&state, user, dec!(1000));

    let (_, body) = call(&state, post_order(user, limit_buy("50", "5"))).await;
    let id = Uuid::parse_str(body["order_id"].as_str().unwrap()).unwrap();

    {
        let books = state.books.lock().unwrap();
        assert_eq!(books.get("AAPL").unwrap().best_bid(), Some(dec!(50)));
    }

    call(&state, delete_order(user, id)).await;

    let books = state.books.lock().unwrap();
    assert_eq!(books.get("AAPL").unwrap().best_bid(), None);
}

// --- market data WebSocket ---

/// Insert a resting limit order straight into the symbol's book (no risk/seq).
/// Lets a market-data test exercise depth without the order pipeline.
fn seed_resting_order(state: &AppState, symbol: &str, side: Side, price: Decimal, qty: Decimal) {
    let order = Order {
        id: Uuid::new_v4(),
        symbol: symbol.to_string(),
        side,
        order_type: OrderType::Limit,
        price: Some(price),
        quantity: qty,
        remaining: qty,
        sequence_id: 0,
        timestamp_us: 0,
    };
    state
        .books
        .lock()
        .unwrap()
        .entry(symbol.to_string())
        .or_insert_with(|| OrderBook::new(symbol))
        .add_limit_order(order);
}

/// Spawn the real server on an OS-chosen port, connect a real WS client to
/// `path`, read the first message, and parse it as JSON.
async fn connect_and_read(state: AppState, path: &str) -> Value {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app(state)).await.unwrap();
    });

    let url = format!("ws://{addr}{path}");
    let (mut ws, _resp) = tokio_tungstenite::connect_async(url).await.unwrap();
    let msg = ws.next().await.unwrap().unwrap();
    serde_json::from_str(msg.to_text().unwrap()).unwrap()
}

/// Parse a `[price, qty]` JSON level into Decimals (rust_decimal serializes as strings).
fn level(v: &Value) -> (Decimal, Decimal) {
    let price = v[0].as_str().unwrap().parse().unwrap();
    let qty = v[1].as_str().unwrap().parse().unwrap();
    (price, qty)
}

#[tokio::test]
async fn market_ws_streams_depth_snapshot() {
    let state = AppState::new();
    seed_resting_order(&state, "AAPL", Side::Bid, dec!(100), dec!(5));
    seed_resting_order(&state, "AAPL", Side::Ask, dec!(101), dec!(3));

    let snapshot = connect_and_read(state, "/ws/market/AAPL").await;

    assert_eq!(snapshot["symbol"], "AAPL");

    let bids = snapshot["bids"].as_array().unwrap();
    assert_eq!(bids.len(), 1);
    assert_eq!(level(&bids[0]), (dec!(100), dec!(5)));

    let asks = snapshot["asks"].as_array().unwrap();
    assert_eq!(asks.len(), 1);
    assert_eq!(level(&asks[0]), (dec!(101), dec!(3)));
}

#[tokio::test]
async fn market_ws_unknown_symbol_returns_empty_snapshot() {
    let state = AppState::new();

    let snapshot = connect_and_read(state, "/ws/market/MSFT").await;

    assert_eq!(snapshot["symbol"], "MSFT");
    assert!(snapshot["bids"].as_array().unwrap().is_empty());
    assert!(snapshot["asks"].as_array().unwrap().is_empty());
}

#[tokio::test]
async fn market_ws_pushes_snapshot_on_new_order() {
    let state = AppState::new();
    let user = Uuid::new_v4();
    seed_wallet(&state, user, dec!(1000));

    // Real server sharing `state`'s Arcs (incl. the broadcast Sender); keep
    // `state` so we can drive an order through `call` and trigger a publish.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server_state = state.clone();
    tokio::spawn(async move {
        axum::serve(listener, app(server_state)).await.unwrap();
    });

    let url = format!("ws://{addr}/ws/market/AAPL");
    let (mut ws, _resp) = tokio_tungstenite::connect_async(url).await.unwrap();

    // Initial frame (empty book). Reading it proves the socket has subscribed,
    // so the publish below can't race ahead of the subscription.
    let initial: Value =
        serde_json::from_str(ws.next().await.unwrap().unwrap().to_text().unwrap()).unwrap();
    assert!(initial["bids"].as_array().unwrap().is_empty());

    // Placing a resting buy publishes a fresh snapshot on the channel.
    let (status, _) = call(&state, post_order(user, limit_buy("100", "5"))).await;
    assert_eq!(status, StatusCode::ACCEPTED);

    // Second frame is the push: it reflects the new bid.
    let pushed: Value =
        serde_json::from_str(ws.next().await.unwrap().unwrap().to_text().unwrap()).unwrap();
    let bids = pushed["bids"].as_array().unwrap();
    assert_eq!(bids.len(), 1);
    assert_eq!(level(&bids[0]), (dec!(100), dec!(5)));
}
