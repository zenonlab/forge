# Read by `bash -s -- <command...>` on the other system from its standard input, which then carries one number a line:
# the tokens the build may hold NOW. One block: bash reads it whole before it runs, the rest of the input is the numbers.
{
  jobs=/tmp/forge-jobs-$$
  rm -f "$jobs"
  # No fifo here: the build runs with cargo's own fixed jobs, as if nothing were lent.
  mkfifo -m 600 "$jobs" || exec "$@" </dev/null
  exec 7<>"$jobs" 8<&0 </dev/null
  (
    have=0
    while read -r want <&8; do
      # Too many: `head` waits in the kernel for each token cargo gives back. Tokens added again meanwhile feed it first:
      # what cargo can hold is always the last number read, and nothing is counted twice.
      if [ "$want" -gt "$have" ]; then printf "%$((want - have))s" "" >&7
      elif [ "$want" -lt "$have" ]; then head -c "$((have - want))" <&7 >/dev/null &
      fi
      have=$want
    done
  ) &
  relay=$!
  CARGO_MAKEFLAGS="-j --jobserver-auth=fifo:$jobs" "$@" 7>&- 8<&-
  code=$?
  kill "$relay" 2>/dev/null
  printf "%4096s" "" >&7   # ends each `head` still waiting
  rm -f "$jobs"
  exit "$code"
}
