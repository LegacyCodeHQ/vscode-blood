# Anomaly Blood parser

The parser, scanner, and highlight query come from
[Blood v0.0.28](https://github.com/anomalyco/blood/tree/v0.0.28/editors/tree-sitter)
at `c3b7430`. The grammar, scanner, and highlight query match v0.0.27. This
includes upstream's handling of tagged strings, literal
dollar syntax in test and property names, and dotted `try` expressions.
Generate `src/parser.c` and the headers in the upstream grammar directory with
`tree-sitter generate --abi 15` using Tree-sitter CLI 0.27.1.
The bundled C sources let Cargo build the language server without installing
the Tree-sitter CLI or fetching the grammar.
