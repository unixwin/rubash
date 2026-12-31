x=a
trap 'echo "DEBUG:$?:$x" >&2' DEBUG
(
  (
    {
      v=$(
        outer() {
          local x=$1
          inner() {
            local -i n=$#
            i=0
            until (( i >= 2 )); do
              (( ++i ))
              x+=z
              printf '%s ' "5:$x:$i:$j"
              :
              if (( i > 1 )); then continue; fi
              :
            done
          }
          inner "$@" || echo "caught:$?"
          echo "fn:$?:$x"
        }
        outer ab "$x"
      )
      echo "sub:$?:$v"
    } 2>out
    echo "fd:$?"
    while IFS= read -r v; do echo "file:$v"; done <out
    exit "$?"
  ) &
  wait -n -p who
  echo "wait:$?:${who:+set}"
)
trap - DEBUG
