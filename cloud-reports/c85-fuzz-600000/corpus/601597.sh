x=ax
(
  set -m
  (
    if ! false; then
      i=0
      until (( i >= 2 )); do
        (( ++i ))
        for j in a b; do
          if (( i == 2 )); then break 2; fi
          outer() {
            local x=$1
            inner() {
              local -i n=$#
              {
                x+=z
                printf '%s ' "30:$?:$x" >&2
                false
              } 2>&1 >out
              echo "fd:$?"
              while IFS= read -r v; do echo "file:$v"; done <out
            }
            inner "$@"
            echo "fn:$?:$x"
          }
          outer "$x" b
          echo "iter:$?:$i"
        done
      done
    else
      echo "no:$x"
    fi
    exit 0
  ) &
  wait -f %+
  echo "wait:$?"
)
exit "$?"
