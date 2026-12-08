# Format foreign imports and unsafe expressions

Status: proposed; implementation and execution pending.

Preserve import jvm and import dotnet qualified names and aliases; preserve exact foreign spelling. Format unsafe blocks without moving calls across lexical boundaries. Require idempotence and parse-format-parse equivalence.

## Acceptance

- Add positive and negative automated tests for the contract above.
- Verify compatibility with existing grammar or package schema before adoption.
- Record actual execution evidence; do not count skipped tests.
