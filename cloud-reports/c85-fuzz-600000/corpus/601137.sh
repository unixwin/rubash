x=b
(
  set -m
  (
    trap 'echo "ERR:$?:$x" >&2' ERR
    v=$(
      outer() {
        local x=$1
        inner() {
          local -i n=$#
          for ((i=1;i<=3;i++)); do
            :
            x+=z
            printf '<%s>\n' "3:$?:$x" >&2
            echo "err:$x" >&2
            if (( i == 2 )); then continue; fi
          done
          return "$?"
        }
        inner "$@"
        echo "fn:$?:$x"
      }
      outer "$x" b
    )
    echo "sub:$?:$v"
    trap - ERR
  ) &
  wait -f %+
  echo "wait:$?"
)
