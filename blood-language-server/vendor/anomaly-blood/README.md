# Anomaly Blood parser

The scanner and highlight query come from [Blood v0.0.23](https://github.com/anomalyco/blood/tree/v0.0.23/editors/tree-sitter) at `f3fc22cb0beab5bef698feaf274a7d472deb61af`.
Generate `src/parser.c` and the headers in the upstream grammar directory with
`tree-sitter generate --abi 15` using Tree-sitter CLI 0.27.1.
The bundled C sources let Cargo build the language server without installing
the Tree-sitter CLI or fetching the grammar.
