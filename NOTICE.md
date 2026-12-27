# NOTICE

npln-protocol is free software under the **GNU Affero General Public License, version 3 or later** (`LICENSE`), with the
additional terms in `ADDITIONAL-TERMS.md` (SPDX: `AGPL-3.0-or-later`). Copyright (C) 2026 anarqz and contributors.

It was part of NobodyPlaysLonelyNow (github.com/InfinityMP/NobodyPlaysLonelyNow) until December 2026: its contracts, lobby,
gateway, tickets and product names. Their history came along. Until its commit 144f092 that code was under the GNU GPL, version 3 or
later: those versions keep that license. Every contributor agreed to the change.

## Code from MKWMP

The crates in `rust/` are adapted from MKWMP (now github.com/anarqz/MKWRecompMP), Copyright (C) 2026 Alexandre (anarqz) and contributors, GNU
General Public License, version 3 or later, at its commit 7d3682a (release 1.9.1). The changes: nothing here is one game's or one
product's (a product's names come from `rust/product`), a game's rules are a trait the game implements
(`rust/lobby/src/rules.rs`), and the lobby carries the services other games ask for (messaging, two sessions at once,
external ids, game invitations, short user ids).

## Facts from other projects

`contracts/nn/npln/toyohr/v1/toyohr.proto`, `rust/lobby/src/toyohr.rs` and the friend list in `rust/lobby/src/social.rs` (its flags and the
message that ends it) are our own text and code. The field numbers, types and what the client accepts, which they describe, were published by kinnay/NPLN-Protocols, openpak/npln (AGPL-3.0) and Lumysia/nxroomserver
(AGPL-3.0). None of their code is here.

## Third-party components

The Rust crates it depends on (tokio, h2, rustls, tonic, prost, ed25519-dalek, serde and others) are under the MIT, Apache-2.0 and other licenses, each its
own; `rust/Cargo.lock` lists them.
