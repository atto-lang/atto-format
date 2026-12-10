> **AI agent instructions (organization-wide):** Before working on code, issues, or pull requests, read and follow the [organization `AGENTS.md`](https://github.com/atto-lang/.github/blob/main/AGENTS.md), including its **merge-first stealth-development policy**. Honor any repository-local `AGENTS.md`, explicit holds, and GitHub-enforced rules.

# atto-format

Canonical code formatter and formatting rules for AttoLang source code.

## Naming migration and language authority

This repository is maintained at [atto-lang/atto-format](https://github.com/atto-lang/atto-format); use `https://github.com/atto-lang/atto-format.git` for Git remotes and canonical `.atto` source examples. The normative language contract is [atto-spec](https://github.com/atto-lang/atto-spec), with executable guest evidence tracked by [atto-platform-conformance](https://github.com/atto-lang/atto-platform-conformance). Follow current ownership, borrowing, effects, actor, and syntax rules there; do not infer implemented features from a README or unexecuted CI.

## Purpose

Specify deterministic formatting and round-trip parsing behavior.

## Repository responsibilities

- Keep interfaces, schemas, and behavior documented in a backend-neutral form where applicable.
- Use test fixtures and reproducible evidence to distinguish proposed behavior from implemented behavior.
- Record breaking changes, migration notes, and dependencies on other AttoLang components.

## Return-type formatting rule

Named AttoLang callables must explicitly declare a return type, including `-> void`. Explicit `-> infer` is accepted but a concrete type is preferred. The lexical formatter preserves these annotations, does not synthesize a result for omitted annotations, and refuses to normalize malformed unannotated method headers. A verified formatter rewrite still requires the real compiler to accept both programs and emit byte-identical guest artifacts. See [atto-spec](https://github.com/atto-lang/atto-spec/blob/main/language/explicit-callable-return-types-v1.md).

## Unsafe-block layout (target only)

[Unsafe block layout v1](docs/unsafe-blocks-v1.md) preserves lexical `unsafe { }` scope, nested braces, explicit unsafe callable headers, and safe near-miss literals. This is not an implemented formatter rewrite or compiler/guest parity claim.

## Validation

Validation should rely on checked-in tests and exact-commit CI results. When reporting parity, distinguish **passed**, **failed**, **unsupported**, and **not executed**. Avoid inferring guest-runtime support from host-only tests.

## Status and development

This README records the intended role of this repository; it is not a claim of feature completeness. Consult the source tree and workflow files for actual implementation and verified build commands. Contributions should preserve compatibility with the canonical language contract.

## Ecosystem

- [AttoLang](https://github.com/atto-lang)
- [Language specification](https://github.com/atto-lang/atto-spec)
- [Cross-platform conformance](https://github.com/atto-lang/atto-platform-conformance)

## Repository ownership and contribution routing

**Belongs here:** Deterministic AttoLang formatting rules, parser-compatible token/layout preservation, formatting golden fixtures and idempotence tests.

**Belongs elsewhere:** Parser/typechecker semantics belong in atto-source.* and atto-spec; VS Code/Sublime editor packaging belongs in atto-vscode/atto-sublime.

**Security and portability boundary:** Formatter may normalize whitespace but must not change tokens, ownership qualifiers, operators or program meaning. Require parse-roundtrip, negative and idempotence tests.

AttoLang is the canonical project name; new source, examples and documentation use `.atto` and the `atto-lang` repository organization. This README defines scope, not feature readiness.

**Acceptance:** name the exact source SHA/tree, runtime/toolchain, positive and negative checks and execution receipt before claiming support. Host-only tests and empty CI steps do not prove guest execution.

## Out-of-line constructor header whitespace (target v1)

The supported constructor *header* spellings `constructor (Counter)(int initial)`,
`constructor (Counter) (int initial)`, and `constructor(Counter) (int initial)`
are lexically identical. The bounded `normalize_callable_headers` pass now
canonicalizes **complete** `: self { ... }` out-of-line declarations to
`constructor (Counter)(int initial): self { ... }`. It preserves comments,
quoted text, inline `constructor(args)` class bodies, and malformed/incomplete
headers. Idempotence and lexical regression tests cover all three forms.

This is a source-only formatter change. The verified wrapper
`normalize_verified_callable_headers` continues to require the *real*
compiler to produce valid, **byte-identical** guest Wasm before admitting a
rewrite. No claim of class/struct constructor backend parity or state runtime
readiness follows from the lexical tests. Normative contract:
[atto-spec PR #98](https://github.com/atto-lang/atto-spec/pull/98).
Companion Rust frontend change: [atto-source.rs PR #354](https://github.com/atto-lang/atto-source.rs/pull/354).

## Ownership operation normalization (staged v1)

The limited src/ownership-operations.mjs pass preserves distinct ownership
spellings such as copy!! versus copy! !value, borrow! mut, freeze!, weak!,
pin! and drop!. It canonicalizes a recognized lifetime! binder to lt!
without touching quoted text, templates, comments or ambiguous member
syntax. It is **not** a full AttoLang parser/formatter.

The verified wrapper accepts a caller-provided *real guest compiler* and
refuses a rewrite unless both input variants generate identical WebAssembly.
Source-only tests of a stub compiler callback are contract tests, not real
guest-language evidence.

Run locally:
    node --test tests/ownership-operations.test.mjs

Audit follow-up atto-format#14 fixes a previously quadratic formatter
path on 60,000 repeated lifetime binders and adds six stress tests. Both
the lexical context scan and output edit assembly now use bounded linear
work; the 1 MiB source admission cap is unchanged.

Locally verified implementation Git blob:
bb98ca440b418521b38fcb835020d51c105fcf63

Locally verified new stress-test blob:
5bde556210c2ec790f038cd55881aada1d229a89

The Node 22 ownership suite passed **16 tests, 0 failed** locally using
the exact implementation and stress-test blobs; the existing baseline test
fixtures also exercised source/guest binary equivalence. A CI failure before
test execution is **not** a passed runner receipt. This does not establish JVM/LLVM/.NET
guest compiler parity or automatic formatting of unsupported grammar.
Related source and language PRs: atto-source.rs#344, atto-spec#92,
atto-borrow-checker.rs#43 and atto-platform-conformance#76.

## Checked owned Dyn interface-erasure formatting (target v1)

Preserve the author-selected `Dyn<I>(take! owner)`, `(take! owner) as Dyn<I>`, `take! owner as Dyn<I>`, and `val Dyn<I> x = take! owner` spellings. Formatting MUST NOT synthesize or remove `take!`, forge a borrowed-to-owned conversion, or silently change cast precedence. The new `tests/checked_owned_dyn_as_roundtrip.rs` checks lexical preservation, comments/strings and idempotence. This is formatting source-test coverage, not executed compiler/guest runtime proof. Normative contract: [atto-spec checked owned Dyn erasure v1](https://github.com/atto-lang/atto-spec/blob/feat/checked-owned-dyn-as-v1/language/checked-owned-dyn-erasure-v1.md). Rust compiler draft: [#509](https://github.com/atto-lang/atto-source.rs/pull/509).

## Legacy provenance and transfer verification

The historical predecessor was `ores-truffle-oreslang/oreslang-format` (Oreslang / ores-lang; provenance only). Current AttoLang formatting belongs to [atto-format](https://github.com/atto-lang/atto-format); use `atto` and `attoc` for developer and compiler entry points where implemented, and `.atto` for new source. This repository is maintained in `atto-lang`; matching names or imported history do not establish preserved numeric repository identity or code parity. Preserve working legacy `.ores` inputs and historical package/CLI aliases until compiler-backed replacements and consumers are verified. New source follows canonical `.atto` contracts.

Source formatting and tests for supported syntax belong here; type-checker implementation and hidden language changes do not. [atto-lang](https://github.com/atto-lang) maintains language, portable libraries and tooling; [atto-co](https://github.com/atto-co) separately governs commercial deployment, tenant infrastructure, identity, marketplace and billing. Any further original-ID transfer or commercial carve-out requires separate owner authorization and independent security review. This document authorizes no transfer or private-source mirror.

Before an authorized transfer, coordinate in [historical Oreslang migration issue #26](https://github.com/ores-truffle-oreslang/.github/issues/26) and review the authorized runbook. Record source/target administrators, numeric ID, exact SHA/tree, history, visibility, access, rulesets, open PRs/issues, releases, packages, consumers, CI/billing/runners, secrets, deploy keys, apps, webhooks, Pages and rollback ownership. Verify unchanged ID/history/tree and restored controls afterward; execute exact-head tests before changing consumers. Zero-step jobs are NOT_EXECUTED; host-only and source-free checks do not certify compiled guest execution or production capabilities.
