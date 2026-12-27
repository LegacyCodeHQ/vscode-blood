# Anomaly Blood parser

The scanner and highlight query come from [Blood v0.0.24](https://github.com/anomalyco/blood/tree/v0.0.24/editors/tree-sitter) at `41b020de0f8213cccfbd1d538d937ca0eb4b9c1a`.
Generate `src/parser.c` and the headers in the upstream grammar directory with
`tree-sitter generate --abi 15` using Tree-sitter CLI 0.27.1.
The bundled C sources let Cargo build the language server without installing
the Tree-sitter CLI or fetching the grammar.
