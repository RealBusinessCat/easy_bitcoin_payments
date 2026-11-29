#!/usr/bin/env bash
# Checks scripts/is_docs_only.sh, which decides whether CI may skip the heavy checks on a
# pull request. The rule that matters: only documents nothing builds from count, and any
# doubt means the full checks run.
set -euo pipefail
here="$(cd "$(dirname "$0")/.." && pwd)"
script="$here/scripts/is_docs_only.sh"
fail() { echo "FAIL: $1" >&2; exit 1; }
docs_only() { printf '%b' "$1" | bash "$script"; }
expect_docs() { docs_only "$1" || fail "should be docs only: $1"; }
expect_full() { if docs_only "$1"; then fail "should run the full checks: $1"; fi; }

expect_docs 'README.md\n'
expect_docs 'CHANGELOG.md\nAGENTS.md\n'
expect_docs 'docs/START_HERE.md\ndocs/dev/HANDOFF.md\ndocs/dev/archive/PHASE1_PLAN.md\n'
expect_docs 'LICENSE\nSECURITY.md\nCONTRIBUTING.md\n'
expect_docs 'docs/dev/HANDOFF.md'

expect_full ''                                     # nothing listed: do not guess
expect_full '\n'
expect_full 'src/lib.rs\n'
expect_full 'CHANGELOG.md\nsrc/lib.rs\n'           # one code file among documents
expect_full 'docs/barkd-openapi.json\n'            # read by the drift check
expect_full 'docs/barkd-contract.json\n'
expect_full 'docs/diagram.png\n'
expect_full '.github/workflows/ci.yml\n'
expect_full 'scripts/update.sh\n'
expect_full 'Cargo.toml\n'
expect_full 'Cargo.lock\n'
expect_full 'integrations/woocommerce/ebp-bitcoin/readme.txt\n'
expect_full 'integrations/woocommerce/README.md\n' # only the root documents and docs/ count
expect_full 'fuzz/README.md\n'
expect_full 'docs/../src/lib.rs.md\n'              # no path tricks
expect_full '"docs/odd name.md"\n'                 # git quotes unusual names: unreadable, so full checks
expect_full 'docs/a\\b.md\n'
expect_full 'Dockerfile\n'
expect_full 'assets/checkout.js\n'
echo "OK: the docs-only rule skips only plain documents"
