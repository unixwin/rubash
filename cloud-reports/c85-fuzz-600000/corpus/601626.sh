x=by
if (( $# == 0 )); then
  {
    read -r v
    (
      set -m
      (
        outer() {
          local x=$1
          inner() {
            local -i n=$#
            (( n+=1 ))
            printf '%s ' "73:$x" >&2
            (exit 1)
            return "$?"
          }
          inner "$@" && echo "yes:$x"
          echo "fn:$?:$x"
        }
        outer bx
        exit 3
      ) &
      wait %1
      echo "wait:$?"
    )
  } 3>out 2>&1 >&3 <<<"in-$x"
  echo "fd:$?"
  while IFS= read -r v; do echo "file:$v"; done <out
else
  echo "no:$x"
fi
exit "$?"
