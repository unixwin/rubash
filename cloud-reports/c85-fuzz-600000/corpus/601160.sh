x=b
case "$x$i" in
  a*)
    v=$(
      for ((i=1;i<=3;i++)); do
        x+=a
        outer() {
          local x=$1
          inner() {
            local -i n=$#
            trap 'echo "DEBUG:$?:$x" >&2' DEBUG
            (
              set -m
              (
                x+=z
                printf '%s ' "93:$?:$x" >&2
                [[ $x = a* ]]
                exit 0
              ) &
              wait %1
              echo "wait:$?"
            )
            trap - DEBUG
          }
          inner a "$x"
          echo "fn:$?:$x"
        }
        outer "$x" b
        if (( i > 1 )); then continue; fi
      done
    )
    echo "sub:$?:$v"
  ;;&
  b*|*a) echo "also:$?:$x" ;&
  *) echo "other:$x" ;;
esac
exit "$?"
