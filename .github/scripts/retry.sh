#!/bin/sh
# Run a command, retrying with exponential backoff if it fails. For CI steps
# that download things (GitHub releases, apt, Maven) and so fail now and then
# for reasons that go away on their own: throttling, a reset connection.
#   .github/scripts/retry.sh <command> [args...]
# RETRY_ATTEMPTS (default 4) and RETRY_DELAY (seconds before the first retry,
# default 10; doubles each time) tune it. The command must be safe to rerun.
set -u
attempts=${RETRY_ATTEMPTS:-4}
delay=${RETRY_DELAY:-10}
n=1
while :; do
  "$@" && exit 0
  status=$?
  if [ "$n" -ge "$attempts" ]; then
    echo "retry.sh: '$*' failed $n times (exit $status); giving up" >&2
    exit "$status"
  fi
  echo "::warning::retry.sh: '$*' failed (exit $status), attempt $n/$attempts; retrying in ${delay}s" >&2
  sleep "$delay"
  n=$((n + 1))
  delay=$((delay * 2))
done
