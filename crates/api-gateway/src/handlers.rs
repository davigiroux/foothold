use axum::{
    extract::{
        ws::{Message, WebSocket},
        Path, State, WebSocketUpgrade,
    },
    http::StatusCode,
    response::{IntoResponse, Response},
    Json,
};
use matching_engine::{Order, OrderBook};
use risk_engine::RiskError;
use rust_decimal::Decimal;
use tokio::sync::broadcast::error::RecvError::{Closed, Lagged};
use uuid::Uuid;

use crate::auth::{self, AuthUser};
use crate::{
    models::{ExecutionReport, MarketDataSnapshot},
    state::AppState,
};
use crate::{
    models::{PlaceOrderRequest, PlaceOrderResponse, TokenRequest, TokenResponse},
    state::OpenOrder,
};

/// POST /auth/token — exchange a user_id for a signed JWT.
/// Dev-only: no credential check until a user store exists (Postgres rung).
pub async fn issue_token(Json(req): Json<TokenRequest>) -> Json<TokenResponse> {
    Json(TokenResponse {
        token: auth::issue_token(req.user_id),
    })
}

pub enum AppError {
    BadRequest(String),
    Risk(RiskError),
    NotFound,
}

impl IntoResponse for AppError {
    fn into_response(self) -> axum::response::Response {
        let (status, message) = match self {
            AppError::BadRequest(msg) => (StatusCode::UNPROCESSABLE_ENTITY, msg),
            AppError::Risk(err) => (StatusCode::BAD_REQUEST, err.to_string()),
            AppError::NotFound => (StatusCode::NOT_FOUND, "not found".to_string()),
        };
        (status, message).into_response()
    }
}

impl From<RiskError> for AppError {
    fn from(value: RiskError) -> Self {
        AppError::Risk(value)
    }
}

/// POST /orders — validate funds, sequence the order, return 202 + order_id.
///
/// Extractors (the function arguments) are how axum hands you request data:
///   - `State(state)` pulls the shared AppState
///   - `Json(req)`    deserializes the request body into PlaceOrderRequest
///
/// Return type `(StatusCode, Json<...>)` becomes the HTTP response.
pub async fn place_order(
    State(state): State<AppState>,
    AuthUser(user_id): AuthUser,
    Json(req): Json<PlaceOrderRequest>,
) -> Result<(StatusCode, Json<PlaceOrderResponse>), AppError> {
    let (book_side, side) = match req.side.as_str() {
        "buy" => (matching_engine::Side::Bid, risk_engine::Side::Buy),
        "sell" => (matching_engine::Side::Ask, risk_engine::Side::Sell),
        _ => return Err(AppError::BadRequest(format!("invalid side: {}", req.side))),
    };

    let order_type = match req.order_type.as_str() {
        "limit" => matching_engine::OrderType::Limit,
        "market" => matching_engine::OrderType::Market,
        _ => {
            return Err(AppError::BadRequest(format!(
                "invalid order_type: {}",
                req.order_type
            )))
        }
    };

    // TODO: market orders
    let price = req
        .price
        .ok_or(AppError::BadRequest("limit order requires a price".into()))?;

    {
        let mut risk = state.risk.lock().unwrap();
        risk.check_and_lock(user_id, &req.symbol, side, price, req.quantity)?;
    }

    let order = Order {
        id: Uuid::new_v4(),
        symbol: req.symbol.clone(),
        price: req.price,
        side: book_side,
        order_type: order_type.clone(),
        quantity: req.quantity,
        remaining: req.quantity,
        sequence_id: 0,
        timestamp_us: 0,
    };
    let order_id = order.id;

    let sequenced = {
        let mut seq = state.sequencer.lock().unwrap();
        seq.sequence(order)
    };

    let (trades, remaining) = {
        let mut books = state.books.lock().unwrap();
        let book = books
            .entry(sequenced.order.symbol.clone())
            .or_insert_with(|| OrderBook::new(&sequenced.order.symbol));

        let result = match sequenced.order.order_type.clone() {
            matching_engine::OrderType::Limit => book.add_limit_order(sequenced.order),
            matching_engine::OrderType::Market => book.add_market_order(sequenced.order),
        };

        // Settle the fills inline on the hot path (below, once the books lock drops).
        // In a later rung this money movement moves to a cold-path DB-worker consuming
        // the trade stream; for now it runs synchronously here.
        (result.trades, result.remaining)
    };

    {
        let mut risk_engine = state.risk.lock().unwrap();
        let mut registry = state.registry.lock().unwrap();

        for trade in trades {
            // Taker
            risk_engine.settle(
                user_id,
                &req.symbol,
                side,
                price,
                trade.price,
                trade.quantity,
            )?;

            // Maker
            let should_remove = {
                let maker = registry
                    .get_mut(&trade.maker_order_id)
                    .expect("maker registered");
                risk_engine.settle(
                    maker.user_id,
                    &req.symbol,
                    maker.side,
                    maker.price,
                    trade.price,
                    trade.quantity,
                )?;
                maker.remaining -= trade.quantity;
                let _ = state.exec_tx.send(ExecutionReport {
                    user_id: maker.user_id,
                });

                maker.remaining <= Decimal::ZERO
            };

            let _ = state.exec_tx.send(ExecutionReport { user_id });

            if should_remove {
                registry.remove(&trade.maker_order_id);
            }
        }
    }

    let snap = build_snapshot(&state, &req.symbol);
    let _ = state.market_tx.send(snap);

    {
        if remaining.is_some() {
            let mut registry = state.registry.lock().unwrap();
            registry.insert(
                order_id,
                OpenOrder {
                    user_id,
                    symbol: req.symbol,
                    side,
                    price,
                    quantity: req.quantity,
                    remaining: remaining.unwrap().remaining,
                },
            );
        }
    }

    Ok((StatusCode::ACCEPTED, Json(PlaceOrderResponse { order_id })))
}

/// DELETE /orders/:id — cancel a resting order, release its locked funds.
///
/// `Path(id)` extracts the `:id` path segment and parses it as a Uuid.
pub async fn cancel_order(
    State(state): State<AppState>,
    AuthUser(user_id): AuthUser,
    Path(id): Path<Uuid>,
) -> Result<StatusCode, AppError> {
    let open = {
        let mut registry = state.registry.lock().unwrap();
        // Ownership check before removal; a foreign order answers 404 (not
        // 403) so callers can't probe which order ids exist.
        match registry.get(&id) {
            Some(open) if open.user_id == user_id => registry.remove(&id).unwrap(),
            _ => return Err(AppError::NotFound),
        }
    };

    {
        let mut books = state.books.lock().unwrap();
        if let Some(book) = books.get_mut(&open.symbol) {
            book.cancel_order(id);
        }
    }

    {
        let mut risk = state.risk.lock().unwrap();
        risk.release(
            open.user_id,
            &open.symbol,
            open.side,
            open.price,
            open.quantity,
        )?;
    }

    let snap = build_snapshot(&state, &open.symbol);
    let _ = state.market_tx.send(snap);

    Ok(StatusCode::OK)
}

pub async fn market_ws(
    ws: WebSocketUpgrade,
    State(state): State<AppState>,
    Path(symbol): Path<String>,
) -> Response {
    ws.on_upgrade(move |socket| handle_market_socket(socket, state, symbol))
}

async fn handle_market_socket(mut socket: WebSocket, state: AppState, symbol: String) {
    let mut rx = state.market_tx.subscribe();
    let snap = build_snapshot(&state, &symbol);
    let json = serde_json::to_string(&snap).unwrap();
    if socket.send(Message::Text(json.into())).await.is_err() {
        return;
    }

    loop {
        tokio::select! {
            recv_result = rx.recv() => {
                match recv_result {
                    Ok(snap) => {
                        if snap.symbol == symbol {
                            let json = serde_json::to_string(&snap).unwrap();
                            if socket.send(Message::Text(json.into())).await.is_err() {
                                break;
                            }
                        }
                    }
                    Err(Lagged(_)) => continue,
                    Err(Closed) => break,
                }
            }
            client_msg = socket.recv() => {
                // the client sent us something — most importantly, None or a Close = they left
                match client_msg {
                    None => break,
                    Some(Ok(Message::Close(_))) => break,
                    _ => continue
                }
            }
        }
    }
}

fn build_snapshot(state: &AppState, symbol: &String) -> MarketDataSnapshot {
    let depth = {
        let books = state.books.lock().unwrap();
        books.get(symbol).map(|book| book.depth(10))
    };

    let snapshot = match depth {
        Some(d) => MarketDataSnapshot {
            symbol: symbol.to_string(),
            bids: d.bids,
            asks: d.asks,
        },
        None => MarketDataSnapshot {
            symbol: symbol.to_string(),
            bids: vec![],
            asks: vec![],
        },
    };
    snapshot
}
