---
name: rust-learnings
description: Use when answering any Rust question in this project — scan patterns before responding, surface the relevant section if one matches so the user can connect it to something they already learned.
---

# Rust learnings

## How to use

Before answering a Rust question:
1. Scan the quick-reference table for a matching trigger
2. If one matches, quote the full pattern section back — the user may have seen it before and a reminder beats a re-explanation
3. If the question reveals a new pattern worth remembering, add it here

---

## Quick reference

| Trigger in their code | Pattern to suggest |
|---|---|
| `if let Some(x) = ... { Some(f(x)) } else { None }` | `.map()` |
| Needs both of two Options to be Some | `.zip().map()` |
| `let mut flag = false` updated in multiple places | Extract method, inline in condition |
| `if x == Variant::A { } else if x == Variant::B { }` on an enum | `match` |
| `if let Some(x) = ... { use(x) } else { return None }` | `?` operator |
| `return value` as the last line of a function | Drop `return`, no semicolon |
| `if cond { Some(x) } else { None }` | `condition.then_some(x)` |
| `{ field: field, other: other }` in a struct literal | `{ field, other }` shorthand |
| `&mut x` in a function signature | Swap to `x: &mut T` |
| Confused why a function needs `&mut` vs `&` | `&` = read-only, `&mut` = read+write, exclusive |
| Confused why not just pass `T` directly | Passing `T` transfers ownership — caller loses it |
| `let Reverse(price) = *key` inside `.map()` | Destructure directly in closure param: `|(Reverse(price), _)|` |
| Why does `Reverse` appear everywhere, not just the field definition? | `Reverse<Price>` is a different type — every key interaction must use it |
| `async`/future-returning call with no `.await` (esp. `let _ = future;`) — "compiles but does nothing" | Futures are lazy — `.await` it; don't `let _ =` away the `#[must_use]` warning |
| Need to fan out one event to many WS clients / consumers | `tokio::sync::broadcast` — every subscriber gets a clone |
| Awaiting two+ async sources at once (new data **and** client-left) | `tokio::select!` — runs whichever is ready first, cancels the rest |

---

## Patterns

### `.map()` — transform an Option's inner value

**Trigger:** `if let Some(x) = ... { Some(f(x)) } else { None }`

TS analogy: `arr.map(fn)[0]` vs manually checking `arr.length > 0`

```rust
// before
if let Some((price, _)) = self.asks.first_key_value() {
    Some(*price)
} else {
    None
}

// after
self.asks.first_key_value().map(|(price, _)| *price)
```

Rule: if the whole body is `if Some → Some(transform) else → None`, it's always `.map()`.

---

### `.zip().map()` — combine two Options

**Trigger:** needs both Options to be Some to produce a result

TS analogy: `a !== undefined && b !== undefined ? f(a, b) : undefined`

```rust
// before
if let (Some(ask), Some(bid)) = (ask_price, bid_price) {
    Some(ask - bid)
} else {
    None
}

// after
self.best_ask().zip(self.best_bid()).map(|(ask, bid)| ask - bid)
```

Rule: two Options needed together → `.zip().map()`.

---

### Extract method for state-derived booleans

**Trigger:** `let mut is_crossable = false` updated before and inside a loop

```rust
// before — flag computed once, recomputed manually at loop bottom
let mut is_crossable = false;
if order.side == Side::Bid { is_crossable = ...; }
while ... && is_crossable {
    // ...
    is_crossable = ...; // easy to forget this
}

// after — live query, never stale
fn is_crossable(&self, side: Side, price: Price) -> bool { ... }

while remaining > Decimal::ZERO && self.is_crossable(order.side, order_price) {
```

Rule: if a boolean is always derived from current state, don't store it — query it.

---

### `match` over enum instead of `if/else if`

**Trigger:** `if x == Variant::A { } else if x == Variant::B { }`

TS analogy: `switch` — but Rust's `match` is exhaustive (compiler errors if you miss a variant)

```rust
// before
if order.side == Side::Bid { ... } else if order.side == Side::Ask { ... }

// after
match order.side {
    Side::Bid => { ... }
    Side::Ask => { ... }
}
```

Rule: comparing an enum? Always `match`. Compiler will catch missing variants.

---

### `?` operator — early return on None/Err

**Trigger:** `if let Some(x) = maybe { use(x) } else { return None }`

TS analogy: `const x = maybe ?? return null` (not real TS, but the concept)

```rust
// before
if let Some((side, price)) = self.index.get(&id).copied() {
    // ... long block ...
} else {
    None
}

// after
let (side, price) = self.index.get(&id).copied()?;
// ... continues naturally, returns None early if missing
```

Rule: any time you unwrap and return early on None, use `?`.

---

### Drop `return` on final expression

**Trigger:** `return value;` as the last statement in a function

```rust
// before
return MatchResult { trades, remaining: ... };

// after
MatchResult { trades, remaining: ... }
```

Rule: `return` is only for early exits inside a function. Last expression = no `return`, no `;`.

---

### `.then_some()` — conditional Option

**Trigger:** `if condition { Some(x) } else { None }`

TS analogy: `condition ? x : undefined`

```rust
// before
remaining: if incoming_remaining > Decimal::ZERO { Some(order) } else { None }

// after
remaining: (incoming_remaining > Decimal::ZERO).then_some(order)
```

---

### Struct field shorthand

**Trigger:** `{ field: field }` when variable name matches field name

TS analogy: same — `{ bids: bids }` → `{ bids }`

```rust
Depth { bids: bids, asks: asks }  // before
Depth { bids, asks }               // after
```

---

### `&mut` placement in signatures

**Trigger:** `&mut x: SomeType` — `&mut` before the name

```rust
fn fill(&mut queue: VecDeque<Order>)  // wrong — &mut goes on the type
fn fill(queue: &mut VecDeque<Order>)  // correct
```

---

### Passing `T` vs `&T` vs `&mut T` — ownership vs borrowing

**Trigger:** confused why not just pass the value directly instead of a reference

TS analogy: JS always implicitly passes objects by reference. Rust makes you choose explicitly.

| How you pass | Ownership | Caller still has it? |
|---|---|---|
| `T` | transfers to function | ❌ consumed |
| `&T` | borrowed (read-only) | ✅ unchanged |
| `&mut T` | borrowed (read+write) | ✅ modified in place |

Passing by value (`T`) means the function owns it now — when the function ends, it's dropped. That's why `fill_resting` can't take `index: HashMap<...>` by value — `self.index` would be consumed and `OrderBook` would be broken afterward.

Rule: if the caller needs the value after the call, pass a reference. Only pass by value when you genuinely want to transfer ownership.

---

### `&T` vs `&mut T` — shared vs exclusive reference

**Trigger:** confused why a parameter needs `&mut` instead of `&`

TS analogy: `&T` ≈ passing an object with `Object.freeze()` — reads fine, any write is rejected. `&mut T` = normal mutable pass-by-reference.

| | `&T` | `&mut T` |
|---|---|---|
| Read | ✅ | ✅ |
| Write | ❌ | ✅ |
| How many can exist at once | unlimited | exactly one |

```rust
fn read_only(queue: &VecDeque<Order>) { /* can only read */ }
fn mutating(queue: &mut VecDeque<Order>) { queue.pop_front(); /* ok */ }
```

Rule: if the function calls any mutating method (`.remove()`, `.pop_front()`, `-=`, etc.) on the parameter, it needs `&mut`. The compiler will reject it otherwise.

---

### `Reverse<T>` leaks to every key interaction

**Trigger:** "why do I need `Reverse` everywhere, not just at the field definition?"

`Reverse<Price>` is a **different type** from `Price`. It's a newtype wrapper that flips `Ord` — not a flag on the map. So any operation that touches a key must use `Reverse<Price>`, not `Price`.

TS analogy: if your Map was typed `Map<ReverseNumber, V>` where `type ReverseNumber = { value: number }`, you'd have to wrap/unwrap at every call site.

```rust
// Every key interaction uses Reverse<Price>:
self.bids.get_mut(&Reverse(price))        // lookup
self.bids.remove(&Reverse(price))         // remove
self.bids.entry(Reverse(price))           // insert
let Reverse(price) = *key                 // destructure from iteration
```

Why Rust works this way: `BTreeMap` has no comparator argument (unlike C++'s `std::map<K,V,Comparator>`). Idiomatic Rust solution is a newtype that implements `Ord` differently. Clean and zero-cost, but the type appears everywhere keys are used.

---

### Lazy futures — `.await` or nothing happens

**Trigger:** an `async`/future-returning call with no `.await` — code compiles but the work never runs. Classic tell: `let _ = some_future;`, or `axum::serve(...)` sitting on its own line.

Go/TS analogy: `go serve()` (Go) and a Promise-returning `serve()` (JS) both start running *eagerly*. Rust futures are **inert** — they do nothing until `.await`ed (or handed to an executor via `tokio::spawn`).

```rust
// before — compiles, but the server never serves (future created, then dropped)
let _ = axum::serve(listener, app(state));

// after — actually runs, and don't swallow the Result
axum::serve(listener, app(state)).await.unwrap();
```

The trap: most future-returning fns are `#[must_use]`, so the compiler *would* warn "this future does nothing unless awaited" — but `let _ =` explicitly silences that warning. Reserve `let _ =` for values you genuinely want to discard (e.g. the result of a `send().await` you've already awaited), never for an un-awaited future.

Rule: calling an `async fn` does zero work until `.await`. If "it compiles but nothing happens," look for a missing `.await`.

---

### `tokio::sync::broadcast` — fan one event out to many

**Trigger:** one producer, N consumers that each need *every* message (market-data fan-out, shutdown signals).

Go analogy: there's no direct one — Go channels are single-consumer (each value goes to exactly one receiver). `broadcast` is closer to "every goroutine gets a copy of every send."

```rust
// state: keep the Sender; subscribers make their own Receivers
let tx = broadcast::channel::<Snapshot>(256).0;   // (Sender, Receiver); .0 = keep Sender
// producer (hot path) — Err only means "zero receivers", safe to ignore
let _ = tx.send(snapshot);
// consumer (per connection)
let mut rx = tx.subscribe();   // only sees messages sent AFTER this call
match rx.recv().await {
    Ok(msg)            => { /* use it */ }
    Err(Lagged(n))     => { /* fell >capacity behind; skipped to newest */ }
    Err(Closed)        => { /* all senders dropped; stop */ }
}
```

Key facts:
- The payload must be `Clone` — each receiver gets its own copy.
- `channel(N)` capacity = per-receiver ring buffer. A consumer that falls >N behind gets `Lagged(n)` and jumps to the newest — it never blocks the producer (unlike a bounded `mpsc`).
- `subscribe()` only delivers messages sent *after* it's called. Subscribe before you trigger the event you want to observe, or you'll miss it.
- `send` returns `Err` only when there are zero receivers — genuinely nothing to do, so `let _ =` is correct here (contrast the lazy-future trap: that Result is already resolved, not an un-awaited future).

Rule: one-to-many, everyone-gets-everything → `broadcast`. One-to-one work queue → `mpsc`.

---

### `tokio::select!` — await several futures, first one wins

**Trigger:** a loop that must react to more than one async source — e.g. "a new snapshot was published" *and* "the client disconnected." Awaiting them in sequence is wrong: `rx.recv().await` parks the task, so you'd never notice the disconnect until the next publish.

Go analogy: this is Go's `select` over channels. JS analogy: `Promise.race` — but the losing futures are *dropped*, not left running.

```rust
loop {
    tokio::select! {
        msg = rx.recv()      => { /* new data path */ }
        frame = socket.recv() => {        // returns Option<Result<Message,_>>
            match frame {
                None | Some(Ok(Message::Close(_))) => break,  // client gone
                _ => {}                                       // ignore other inbound
            }
        }
    }
}
```

Each arm is `pattern = future => { body }`: `select!` polls all the futures, and whichever is `Ready` first binds to its pattern and runs its body; the rest are cancelled (dropped mid-flight).

**The footgun — cancellation safety.** Because losers are dropped, a future that holds partial state when cancelled can *lose* that state. `broadcast::recv` is cancel-safe (an unconsumed message stays buffered for the next `recv`), which is the only reason the loop above is correct. Before putting a future in a `select!` arm, check it's cancel-safe — many aren't (e.g. a hand-rolled read that buffers partial data). The docs flag this per-method.

Why you need it here: without `select!`, the only way you'd notice a client left is a failed `send` on the *next* publish — minutes later on a quiet symbol, with the task parked holding a receiver the whole time. `select!` lets one task watch both "is there new data?" and "is the client still here?" at once.

Rule: one task, multiple async event sources → `select!`. Confirm every awaited future in an arm is cancellation-safe.

---


## Adding new patterns

When a new Rust pattern comes up in the conversation that's worth remembering, add it here:
1. Row in the quick-reference table (trigger → pattern name)
2. Full section with trigger, TS analogy, before/after, rule
