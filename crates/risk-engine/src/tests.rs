#[cfg(test)]
mod tests {
    use rust_decimal_macros::dec;
    use uuid::Uuid;

    use crate::{RiskEngine, RiskError, Side};

    fn user() -> uuid::Uuid {
        Uuid::new_v4()
    }

    // --- add_wallet / add_position ---

    #[test]
    fn add_position_unknown_user_returns_error() {
        let mut engine = RiskEngine::new();
        let result = engine.add_position(user(), "AAPL".to_string(), dec!(10));
        assert!(matches!(result, Err(RiskError::UserNotFound)));
    }

    #[test]
    fn add_position_known_user_succeeds() {
        let mut engine = RiskEngine::new();
        let id = user();
        engine.add_wallet(id, dec!(1000));
        assert!(engine.add_position(id, "AAPL".to_string(), dec!(10)).is_ok());
    }

    // --- check_and_lock: Buy ---

    #[test]
    fn buy_lock_succeeds_with_sufficient_funds() {
        let mut engine = RiskEngine::new();
        let id = user();
        engine.add_wallet(id, dec!(1000));
        assert!(engine.check_and_lock(id, "AAPL", Side::Buy, dec!(100), dec!(5)).is_ok());
    }

    #[test]
    fn buy_lock_moves_cash_to_locked() {
        let mut engine = RiskEngine::new();
        let id = user();
        engine.add_wallet(id, dec!(1000));
        engine.check_and_lock(id, "AAPL", Side::Buy, dec!(100), dec!(5)).unwrap();
        let wallet = engine.wallet(id).unwrap();
        assert_eq!(wallet.cash_available, dec!(500));
        assert_eq!(wallet.cash_locked, dec!(500));
    }

    #[test]
    fn buy_lock_fails_with_insufficient_funds() {
        let mut engine = RiskEngine::new();
        let id = user();
        engine.add_wallet(id, dec!(100));
        let result = engine.check_and_lock(id, "AAPL", Side::Buy, dec!(100), dec!(5));
        assert!(matches!(result, Err(RiskError::InsufficientFunds { .. })));
    }

    #[test]
    fn buy_lock_unknown_user_returns_error() {
        let mut engine = RiskEngine::new();
        let result = engine.check_and_lock(user(), "AAPL", Side::Buy, dec!(100), dec!(1));
        assert!(matches!(result, Err(RiskError::UserNotFound)));
    }

    // --- check_and_lock: Sell ---

    #[test]
    fn sell_lock_succeeds_with_sufficient_stock() {
        let mut engine = RiskEngine::new();
        let id = user();
        engine.add_wallet(id, dec!(0));
        engine.add_position(id, "AAPL".to_string(), dec!(10)).unwrap();
        assert!(engine.check_and_lock(id, "AAPL", Side::Sell, dec!(100), dec!(5)).is_ok());
    }

    #[test]
    fn sell_lock_moves_stock_to_locked() {
        let mut engine = RiskEngine::new();
        let id = user();
        engine.add_wallet(id, dec!(0));
        engine.add_position(id, "AAPL".to_string(), dec!(10)).unwrap();
        engine.check_and_lock(id, "AAPL", Side::Sell, dec!(100), dec!(5)).unwrap();
        let wallet = engine.wallet(id).unwrap();
        let pos = wallet.positions.get("AAPL").unwrap();
        assert_eq!(pos.available, dec!(5));
        assert_eq!(pos.locked, dec!(5));
    }

    #[test]
    fn sell_lock_fails_with_insufficient_stock() {
        let mut engine = RiskEngine::new();
        let id = user();
        engine.add_wallet(id, dec!(0));
        engine.add_position(id, "AAPL".to_string(), dec!(3)).unwrap();
        let result = engine.check_and_lock(id, "AAPL", Side::Sell, dec!(100), dec!(5));
        assert!(matches!(result, Err(RiskError::InsufficientStock { .. })));
    }

    #[test]
    fn sell_lock_fails_with_no_position() {
        let mut engine = RiskEngine::new();
        let id = user();
        engine.add_wallet(id, dec!(1000));
        let result = engine.check_and_lock(id, "AAPL", Side::Sell, dec!(100), dec!(1));
        assert!(matches!(result, Err(RiskError::NoPosition { .. })));
    }

    // --- release: Buy ---

    #[test]
    fn buy_release_restores_cash() {
        let mut engine = RiskEngine::new();
        let id = user();
        engine.add_wallet(id, dec!(1000));
        engine.check_and_lock(id, "AAPL", Side::Buy, dec!(100), dec!(5)).unwrap();
        engine.release(id, "AAPL", Side::Buy, dec!(100), dec!(5)).unwrap();
        let wallet = engine.wallet(id).unwrap();
        assert_eq!(wallet.cash_available, dec!(1000));
        assert_eq!(wallet.cash_locked, dec!(0));
    }

    #[test]
    fn buy_release_fails_if_nothing_locked() {
        let mut engine = RiskEngine::new();
        let id = user();
        engine.add_wallet(id, dec!(1000));
        let result = engine.release(id, "AAPL", Side::Buy, dec!(100), dec!(5));
        assert!(matches!(result, Err(RiskError::InsufficientFunds { .. })));
    }

    // --- release: Sell ---

    #[test]
    fn sell_release_restores_stock() {
        let mut engine = RiskEngine::new();
        let id = user();
        engine.add_wallet(id, dec!(0));
        engine.add_position(id, "AAPL".to_string(), dec!(10)).unwrap();
        engine.check_and_lock(id, "AAPL", Side::Sell, dec!(100), dec!(5)).unwrap();
        engine.release(id, "AAPL", Side::Sell, dec!(100), dec!(5)).unwrap();
        let wallet = engine.wallet(id).unwrap();
        let pos = wallet.positions.get("AAPL").unwrap();
        assert_eq!(pos.available, dec!(10));
        assert_eq!(pos.locked, dec!(0));
    }

    #[test]
    fn sell_release_fails_if_nothing_locked() {
        let mut engine = RiskEngine::new();
        let id = user();
        engine.add_wallet(id, dec!(0));
        engine.add_position(id, "AAPL".to_string(), dec!(10)).unwrap();
        let result = engine.release(id, "AAPL", Side::Sell, dec!(100), dec!(5));
        assert!(matches!(result, Err(RiskError::InsufficientStock { .. })));
    }

    // --- settle: Buy ---
    //
    // A buyer locked cash at their own limit (`lock_price`). On a fill:
    //   - the reservation for this slice (`lock_price * qty`) leaves `cash_locked`,
    //   - `trade_price * qty` of it is spent (leaves the wallet, goes to the seller),
    //   - the `(lock_price - trade_price) * qty` price improvement refunds to `cash_available`,
    //   - `qty` stock lands in the buyer's position (created if absent).

    #[test]
    fn buy_settle_at_own_price_takes_no_refund() {
        let mut engine = RiskEngine::new();
        let id = user();
        engine.add_wallet(id, dec!(1000));
        engine.check_and_lock(id, "AAPL", Side::Buy, dec!(100), dec!(5)).unwrap(); // locks 500

        // maker priced at the buyer's own limit -> no improvement
        engine.settle(id, "AAPL", Side::Buy, dec!(100), dec!(100), dec!(5)).unwrap();

        let wallet = engine.wallet(id).unwrap();
        assert_eq!(wallet.cash_available, dec!(500)); // 500 stayed unlocked, 500 spent
        assert_eq!(wallet.cash_locked, dec!(0));
        let pos = wallet.positions.get("AAPL").unwrap();
        assert_eq!(pos.available, dec!(5));
    }

    #[test]
    fn buy_settle_below_limit_refunds_price_improvement() {
        let mut engine = RiskEngine::new();
        let id = user();
        engine.add_wallet(id, dec!(1500));
        engine.check_and_lock(id, "AAPL", Side::Buy, dec!(110), dec!(10)).unwrap(); // locks 1100

        // filled at 100 against a resting ask -> (110-100)*10 = 100 refunded
        engine.settle(id, "AAPL", Side::Buy, dec!(110), dec!(100), dec!(10)).unwrap();

        let wallet = engine.wallet(id).unwrap();
        assert_eq!(wallet.cash_available, dec!(500)); // 400 left over + 100 refund
        assert_eq!(wallet.cash_locked, dec!(0));
        assert_eq!(wallet.positions.get("AAPL").unwrap().available, dec!(10));
    }

    #[test]
    fn buy_settle_partial_leaves_remainder_locked() {
        let mut engine = RiskEngine::new();
        let id = user();
        engine.add_wallet(id, dec!(1000));
        engine.check_and_lock(id, "AAPL", Side::Buy, dec!(100), dec!(10)).unwrap(); // locks 1000

        // only 4 of 10 fill this trade
        engine.settle(id, "AAPL", Side::Buy, dec!(100), dec!(100), dec!(4)).unwrap();

        let wallet = engine.wallet(id).unwrap();
        assert_eq!(wallet.cash_locked, dec!(600)); // 6 @ 100 still reserved
        assert_eq!(wallet.positions.get("AAPL").unwrap().available, dec!(4));
    }

    #[test]
    fn buy_settle_creates_position_when_absent() {
        let mut engine = RiskEngine::new();
        let id = user();
        engine.add_wallet(id, dec!(1000)); // no AAPL position yet
        engine.check_and_lock(id, "AAPL", Side::Buy, dec!(100), dec!(5)).unwrap();

        engine.settle(id, "AAPL", Side::Buy, dec!(100), dec!(100), dec!(5)).unwrap();

        let pos = engine.wallet(id).unwrap().positions.get("AAPL").unwrap();
        assert_eq!(pos.available, dec!(5));
        assert_eq!(pos.locked, dec!(0));
    }

    #[test]
    fn buy_settle_fails_if_locked_too_small() {
        let mut engine = RiskEngine::new();
        let id = user();
        engine.add_wallet(id, dec!(1000));
        engine.check_and_lock(id, "AAPL", Side::Buy, dec!(100), dec!(5)).unwrap(); // locks 500

        // trying to settle 10 would need to unlock 1000 > 500 locked
        let result = engine.settle(id, "AAPL", Side::Buy, dec!(100), dec!(100), dec!(10));
        assert!(matches!(result, Err(RiskError::InsufficientFunds { .. })));
    }

    // --- settle: Sell ---
    //
    // A seller locked `qty` stock. On a fill:
    //   - `qty` leaves `positions.locked` for good (it goes to the buyer — it does NOT
    //     return to `available`, unlike `release`),
    //   - `trade_price * qty` cash proceeds land in `cash_available`.
    // `lock_price` is unused on this branch (stock is locked by quantity, not price) —
    // mirroring how `release`'s price arg is dead when selling.

    #[test]
    fn sell_settle_credits_cash_and_consumes_stock() {
        let mut engine = RiskEngine::new();
        let id = user();
        engine.add_wallet(id, dec!(0));
        engine.add_position(id, "AAPL".to_string(), dec!(10)).unwrap();
        engine.check_and_lock(id, "AAPL", Side::Sell, dec!(100), dec!(10)).unwrap(); // locks 10 stock

        engine.settle(id, "AAPL", Side::Sell, dec!(100), dec!(100), dec!(5)).unwrap();

        let wallet = engine.wallet(id).unwrap();
        assert_eq!(wallet.cash_available, dec!(500)); // 5 @ 100 proceeds
        let pos = wallet.positions.get("AAPL").unwrap();
        assert_eq!(pos.locked, dec!(5)); // 5 sold, 5 still resting
        assert_eq!(pos.available, dec!(0)); // sold stock does NOT come back to available
    }

    #[test]
    fn sell_settle_as_taker_earns_full_trade_price() {
        let mut engine = RiskEngine::new();
        let id = user();
        engine.add_wallet(id, dec!(0));
        engine.add_position(id, "AAPL".to_string(), dec!(10)).unwrap();
        engine.check_and_lock(id, "AAPL", Side::Sell, dec!(90), dec!(10)).unwrap();

        // seller crossed up into a resting bid at 100 (above their 90 limit)
        engine.settle(id, "AAPL", Side::Sell, dec!(90), dec!(100), dec!(10)).unwrap();

        // proceeds are the trade price, not the seller's limit: 100 * 10, not 90 * 10
        assert_eq!(engine.wallet(id).unwrap().cash_available, dec!(1000));
    }

    #[test]
    fn sell_settle_fails_if_locked_too_small() {
        let mut engine = RiskEngine::new();
        let id = user();
        engine.add_wallet(id, dec!(0));
        engine.add_position(id, "AAPL".to_string(), dec!(10)).unwrap();
        engine.check_and_lock(id, "AAPL", Side::Sell, dec!(100), dec!(5)).unwrap(); // locks 5

        let result = engine.settle(id, "AAPL", Side::Sell, dec!(100), dec!(100), dec!(10));
        assert!(matches!(result, Err(RiskError::InsufficientStock { .. })));
    }

    // --- settle: guards & conservation ---

    #[test]
    fn settle_unknown_user_returns_error() {
        let mut engine = RiskEngine::new();
        let result = engine.settle(user(), "AAPL", Side::Buy, dec!(100), dec!(100), dec!(1));
        assert!(matches!(result, Err(RiskError::UserNotFound)));
    }

    /// The real correctness net: a full two-party fill must conserve total cash
    /// and total stock. Alice (maker) sells 10 @ 100; Bob (taker) buys 10 @ 110,
    /// filling at Alice's resting price of 100.
    #[test]
    fn settle_conserves_cash_and_stock_across_both_parties() {
        let mut engine = RiskEngine::new();
        let alice = user(); // seller: starts with 0 cash, 10 AAPL
        let bob = user(); // buyer: starts with 1500 cash, 0 AAPL
        engine.add_wallet(alice, dec!(0));
        engine.add_position(alice, "AAPL".to_string(), dec!(10)).unwrap();
        engine.add_wallet(bob, dec!(1500));

        engine.check_and_lock(alice, "AAPL", Side::Sell, dec!(100), dec!(10)).unwrap();
        engine.check_and_lock(bob, "AAPL", Side::Buy, dec!(110), dec!(10)).unwrap();

        // trade price = maker's (Alice's) resting price = 100
        engine.settle(bob, "AAPL", Side::Buy, dec!(110), dec!(100), dec!(10)).unwrap();
        engine.settle(alice, "AAPL", Side::Sell, dec!(100), dec!(100), dec!(10)).unwrap();

        let a = engine.wallet(alice).unwrap();
        let b = engine.wallet(bob).unwrap();

        // exact final balances
        assert_eq!(a.cash_available, dec!(1000)); // sold 10 @ 100
        assert_eq!(a.positions.get("AAPL").unwrap().locked, dec!(0));
        assert_eq!(b.cash_available, dec!(500)); // 1500 - 1000 spent
        assert_eq!(b.cash_locked, dec!(0));
        assert_eq!(b.positions.get("AAPL").unwrap().available, dec!(10));

        // conservation
        let total_cash = a.cash_available + a.cash_locked + b.cash_available + b.cash_locked;
        assert_eq!(total_cash, dec!(1500)); // unchanged from the start

        let alice_stock = {
            let p = a.positions.get("AAPL").unwrap();
            p.available + p.locked
        };
        let bob_stock = b.positions.get("AAPL").unwrap().available;
        assert_eq!(alice_stock + bob_stock, dec!(10)); // the 10 shares just moved
    }
}
