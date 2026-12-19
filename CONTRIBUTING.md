# Contributing

Thank you for your interest. This repository is maintained by a small team, so the rules are short.

- Open an issue before a large change. One pull request, one topic.
- Every fix comes with a test that fails before the change.
- Run `scripts/ci-local.sh` before you open a pull request. It runs format, clippy, tests and the wasm build.
- Do not change public function names or contract types: they must match deployed interfaces.
- Never commit a key, a `.env` file or a wasm binary.
- Security issues go to the address in [SECURITY.md](SECURITY.md), not to a public issue.
- State your use of AI in every pull request: which tool and for which part. If you used none, say so.

The license of this repository is not decided yet. Please wait for it before sending code.
