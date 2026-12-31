# Changelog

All notable changes to this project are documented here.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Changed

- `Catalog::fold_toml` now refuses positional arrays in place of a score or a sleeve with `FoldError::Parse`, matching `Catalog::fold_yaml`. These records must be tables with named fields: standard tables, inline tables and dotted keys still work, as do the arrays used for `sleeves`, `when_exactly`, `enabled_by` and `disarm_when`.
- Docs: the README says that downstream users on Rust 1.80 with feature `fold` must pin `indexmap` to 2.11.4, because newer `indexmap` releases need Rust 1.82 or later.

### Fixed

- `Catalog::fold_yaml` refuses a repeated key in `scores` or in a sleeve's `knobs` with the new `FoldError::DuplicateMapKey`, which names the map and the key. The later entry used to replace the earlier one silently, which could drop a score's `enabled_by` gate or change a knob.
- A score with `max_age` = `u16::MAX` (65535) expires on its 65536th in-play own tick. The in-play age saturates at 65535, so the check `live_ticks > max_age` was never true and the score never expired. The age past 65535 is now tracked internally; every other `max_age` behaves as before.
- CI builds on Rust 1.80 again: `Cargo.lock` is now committed and holds dependency versions that support the stated MSRV. Newer releases of criterion's dependencies need edition 2024. Clippy errors on 1.80 are fixed.
- Fold rejects unknown fields in a YAML/TOML policy with `FoldError::Parse`. A misspelled `enabled_by` or `observe_only` used to be ignored, which left a score ungated or an observe-only sleeve live. Any other extra field in the document is now refused too, including extra top-level sections.
- Fold refuses YAML/TOML knob values that are NaN or positive or negative infinity with `FoldError::Parse`, naming the sleeve, the knob and the value. These values used to be stored in the folded policy. Finite knobs are unchanged.
- Fold refuses a catalog with two names on one key bit, with `FoldError::DuplicateName` giving both names and the bit. Two extras on one bit used to fold, so a sleeve authored for one also matched the other. Two scores on one id used to fail as `EnablementOrder`, which blamed the document.
- A score past `max_age` stays off until its raw classifier falls. The age used to reset at the cap, so with raw still true the score was off for one pulse and then back in play for another full `max_age`.
- `sticky` holds a score for whole own ticks after its raw classifier was last true, however often the host pulses. With `period` above 1, the last held own tick used to end after one pulse: `period: 12, sticky: 1` could hold for one pulse instead of twelve. After a gap longer than the hold, the score used to be in play for one more pulse.
- A score with `sticky` = `u16::MAX` (65535) now holds for the full 65535 own ticks after its raw classifier falls. `sticky_left` stores `sticky + 1` in a `u16`, so `u16::MAX` saturated at 65535 and dropped one own tick early (after 65534 ticks). The single `u16::MAX + 1` state is now tracked in a 64-bit mask inside `EntityState`; every other `sticky` value behaves as before.

## [0.2.0] — 2026-08-30

Breaking: `Lifted` is no longer `Copy`; one pulse can emit several `Msg`s.

### Added

- `Lifted::Batch` / `into_msgs` / `from_msgs` (`alloc`). One pulse may lift Setup+Arm+Fire without stuffing a `Vec` into `Msg`.
- `ScoreSpec::max_age` (own-ticks, `0` = no cap) and `disarm_mask` (any already in-play score bit forces off). Fold: `max_age`, `disarm_when`.
- `PortExecutive::pulse`: lift → apply each msg → admit each cmd. No I/O, no kernel, no `revise`.
- ADR 0021.

### Changed

- `Lifted` dropped `Copy` so `Batch(Vec<M>)` can exist.

## [0.1.0] — 2026-08-30

First crates.io release of the **policy kernel**. `0.x` is not SemVer-stable.

### Added

- Policy kernel: `Key`, `ScoreSpec`, `Table`, `Folded`, `step_entity`. Exact lookup; unauthored → none. Hysteresis and enablement DAG. Criterion bench `step_entity`.
- Feature `fold`: YAML/TOML compiled **once** into `Policy` (`Catalog` of Rust kinds → exact table + knobs). No document in `step`.
- Feature `machine`: blanket `IntentionMachine` for `newton_machine::Runtime<M>` (crates.io 0.2.1).
- ADR 0020: kernel sits beside the chart (`step_entity` does not `apply`; Newton `project()` may join the key as extra bits).
- `Revision` lift signature (now + changed fact; no cloned previous store).
- `IntentionMachine::restore`, `Mandate::freshness_bound`, generic `OpenGateway<Cmd>`, `ProgramParts` associated-type bounds, `alloc` `MemoryStore`.
- GitHub-only examples: `aapl_1m` (April 2026 lake) and `mosquito` (500 ms camera; intern is `mosquito_policy.toml`).
- CI: fmt, clippy `-D warnings`, tests, docs.

### Changed

- Policy kernel is the crate **end-goal** (ADRs 0016–0019). `0.0.0` named the ports; `0.1.0` ships the kernel and Fold.

## [0.0.0] — 2026-08-28

Unpublished seed (ontology freeze).

### Added

- Seed crate **`newtonian-core`**: ports, belief/mandate/lift/gateway/skill traits.
- Optional `exec` module (named pulse; not a third crate).
- rustbrain goals, ADRs, concepts, edge cases, and v0 roadmap.
- Honest non-goals: not a desk, not a required interpreter, not BDI-CTL.

### Changed

- Cargo name `newton-core` → `newtonian-core` (crates.io `newton-core` is an unrelated zkVM SDK).
- Family is two crates (`newton-machine` + `newtonian-core`), not three. See ADR 0015.

[Unreleased]: https://github.com/shan-alexander/newtonian-core/compare/0.2.0...HEAD
[0.2.0]: https://github.com/shan-alexander/newtonian-core/releases/tag/0.2.0
[0.1.0]: https://github.com/shan-alexander/newtonian-core/releases/tag/0.1.0
[0.0.0]: https://github.com/shan-alexander/newtonian-core
