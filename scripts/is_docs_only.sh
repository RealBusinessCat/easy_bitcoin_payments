#!/usr/bin/env bash
# Reads the names of the files a pull request changes, one per line, on standard input.
# Exit 0 ("docs only") when there is at least one name and EVERY name is a plain text
# document nothing builds or tests from: the root documents (README, CHANGELOG,
# CONTRIBUTING, SECURITY, AGENTS), LICENSE, or a .md file under docs/.
# Exit 1 for anything else, for no names at all, and for any name it cannot read: when in
# doubt the full checks run. (docs/*.json is NOT a document here: the barkd drift check reads
# it. Release steps read CHANGELOG.md, but only when a tag is cut, and the full checks run on
# every merge to main.)
set -u
seen=0
while IFS= read -r name || [ -n "$name" ]; do
  [ -n "$name" ] || continue
  seen=1
  case "$name" in
    README.md | CHANGELOG.md | CONTRIBUTING.md | SECURITY.md | AGENTS.md | LICENSE) ;;
    docs/*.md)
      # Only plain names: no ".." parts and no quotes or backslashes git adds to odd names.
      case "$name" in
        *..* | *\"* | *\\*) exit 1 ;;
      esac
      ;;
    *) exit 1 ;;
  esac
done
[ "$seen" = 1 ]
