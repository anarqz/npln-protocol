# npln-protocol

A server for NPLN, the online protocol that several console games share: sign-in, matchmaking, game sessions, Gamesync documents,
friends, messaging and app config, over gRPC and TLS. It is a Rust library for a multiplayer mod's own server. It knows no game's rules, no
accounts and no network of servers: the program that uses it brings those.

| Here | What it is |
| --- | --- |
| `contracts/`, `rust/contracts` | the protocol's messages, and the crate generated from them |
| `rust/lobby` | the lobby as a state machine without sockets (`Core`), `GameRules`, what a game adds to it, and `Players`, who may sign in |
| `rust/gateway` | its transport: TLS, HTTP/2 and gRPC framing, the files a game sends and fetches over HTTP, TURN, the NAT probe responder, the voice and video relay |
| `rust/npln` | the two together, listening (`npln::serve_core`), and the certificate a game's patch trusts |
| `rust/ticket` | seat tickets (Ed25519): one way for a server of yours to say who plays, for a lobby that has no accounts |
| `rust/product` | the names a mod and its servers are released under, installed once per process |

Where only a game could show what a client of the protocol does, a comment says which one.

## Using it

```toml
lobby = { git = "https://github.com/anarqz/npln-protocol", rev = "<commit>" }
gateway = { git = "https://github.com/anarqz/npln-protocol", rev = "<commit>" }
npln = { git = "https://github.com/anarqz/npln-protocol", rev = "<commit>" }
product = { git = "https://github.com/anarqz/npln-protocol", rev = "<commit>" }
```

```rust
product::install(MY_PRODUCT);
let core = lobby::Core::with_players(config, lobby::Policy::default(), Arc::new(MyRules), Arc::new(MyPlayers));
npln::serve_core(core, addresses, None).await?;
```

- **`MyRules`** implements `lobby::GameRules`: the game's tenant and user ids, its builds, lobby sizes, the sessions it holds at once, the
  documents its members may write, the name it shows, its groups, and what the server keeps for a session (`SessionRules`). Every
  method has a default, which is "the game adds nothing". `lobby::testkit` (feature `testkit`) is a game-like client for tests of a game's rules.
- **`MyPlayers`** implements `lobby::Players`: whom a sign-in token belongs to. Players are known by a key that never changes, so a new
  name is the same player. `rust/lobby/src/players.rs` says what else your program tells the Core: who still plays, their friends, who is banned.
  Or let a server of yours sign tickets, and give their public keys to `lobby::Core::with_rules` in its`CoreConfig { ticket_keys, require_ticket: true, .. }`. **Without`require_ticket`, the default for tests on one PC, anybody gets in under any name.**
- **The seat server** in the comments is any program of yours that signs those tickets and tells the lobby who still plays, and its **launcher** is whatever players sign in with.
  With `Players` there is neither. In `MY_PRODUCT`, `game` is the same as `id` unless you list your servers somewhere under another name, and`ticket_prefix` can be any word.

`rust/npln/tests/own_players.rs` is a whole server program: a certificate of its own, players of its own, two games that meet.

    cd rust
    cargo test

## Rules

- No game data, decompiler output, symbol tables or reverse-engineering notes in this repository: code only.
- Nothing here contacts the official servers of a platform or a game studio.
- Not affiliated with, endorsed by or connected to Nintendo or any game's publisher or developer. The names of games and services are
  used only to say what this software works with.

License: GNU AGPL, version 3 or later (`LICENSE`), with the terms in `ADDITIONAL-TERMS.md`. Nothing built on this has to credit it; a server whose
code you changed must offer its source to its players. `NOTICE.md` says where the code comes from. NEX, which earlier games of the same
platform speak, is in https://github.com/anarqz/nex-protocol.
