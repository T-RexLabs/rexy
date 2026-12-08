#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/../web"

for module in ./*.js ./review/*.js; do
  printf 'Checking %s\n' "$module"
  node --input-type=module --check < "$module"
done

node --test ../tests/calendar-card.mjs ../tests/navigation.mjs
