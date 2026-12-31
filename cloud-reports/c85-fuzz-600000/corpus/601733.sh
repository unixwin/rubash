x=by
(
  set -m
  (
    {
      read -r v
      if [[ -n $x ]]; then
        set -T
        trap 'echo "RETURN:$?:$x" >&2' RETURN
        v=$(
          printf '<%s>\n' "45:$x" >&2
          echo "err:$x" >&2
        )
        echo "sub:$?:$v"
        trap - RETURN
      else
        echo "no:$x"
      fi
    } &>out <<<"in-$x"
    echo "fd:$?"
    while IFS= read -r v; do echo "file:$v"; done <out
    exit "$?"
  ) &
  wait %1
  echo "wait:$?"
)
exit "$?"
