# Anomaly Blood parser

The parser, scanner, and highlight query come from
[Blood `dev`](https://github.com/anomalyco/blood/tree/45e3ef80b4d8e082e819e4ff818c0b6b2e73afa9/editors/tree-sitter)
at `45e3ef80b4d8e082e819e4ff818c0b6b2e73afa9`. This includes upstream's
editor fixes for `let assert`, standalone generic-applied values, trailing
typed pipe closures, generic-argument separators, and dotted method names.
Generate `src/parser.c` and the headers in the upstream grammar directory with
`tree-sitter generate --abi 15` using Tree-sitter CLI 0.27.1.
The bundled C sources let Cargo build the language server without installing
the Tree-sitter CLI or fetching the grammar.
