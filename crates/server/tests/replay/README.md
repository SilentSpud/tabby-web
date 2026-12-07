# Fixture replay

`cargo test -p tabby-server --test replay` replays every variant's `fixtures/contract/<variant>/_sequence.json`
in order against the Rust router, on an in-memory SQLite seeded like `contract/seed.py`. Every step runs, so state
evolves as it did under Django, but only enabled cases are asserted.

A case is enabled by a line in `enabled/*.txt`: `case` for every variant, or `variant/case` for one. Each area
keeps its own file, so parallel branches don't conflict. A case whose behaviour changed on purpose (plan §3.6) stays
disabled here and gets its own test against `fixtures/bugs/<id>.json`; note it in the area's file as a comment.

Compared: status; `content-type`, `location`, the CSP, frame, CORS, `cache-control`, nosniff and referrer headers
(CORS, `location` and the CSP must also be absent when the fixture lacks them); `Set-Cookie` names and attributes;
JSON bodies, with the placeholders from `contract/README.md` matching any value of their kind. Not compared:
`vary`, `allow`, `content-disposition`, HTML and binary bodies.

Login steps go through `login()` in `replay.rs`.
