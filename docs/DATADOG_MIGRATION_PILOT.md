# Draft: Specify lossless formatting agreement with tooling CST

Keep existing formatter as canonical formatting implementation. A proposed tree-sitter-atto CST may supply token boundaries and recovery context but never authorize semantic rewrites. Verify format(format(s))=format(s), compiler-admitted AST/semantic equivalence before/after formatting, comment preservation, Unicode byte spans and stable handling of incomplete code. Test ownership bangs, actor declarations, nested delimiters and generics with current spec fixtures. Do not apply formatting when recovery makes a transformation ambiguous. First implementation: shared golden corpus and compiler-backed round-trip checks, then optional CST adapter.

## Dependencies and gates
See [syntax agreement](https://github.com/atto-lang/atto-spec/pull/522), [native analyzer](https://github.com/atto-lang/atto-static-analysis.rs/pull/13), [benchmark protocol](https://github.com/atto-lang/atto-benchmarks/pull/16) and [incremental index](https://github.com/atto-lang/atto-index.rs/pull/132). Reconcile existing work before implementation. No implemented feature or executed-test claim.
