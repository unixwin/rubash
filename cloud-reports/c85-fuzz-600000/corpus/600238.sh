x=ab
case "$x" in
  [ab]*)
    for ((i=1;i<=3;i++)); do
      for j in a b; do
        if (( i > 1 )); then break 2; fi
        outer() {
          local x=$1
          inner() {
            local -i n=$#
            (
              set -m
              (
                x+=z
                printf '<%s>\n' "55:$?:$x"
                (exit 7)
                exit 3
              ) &
              wait %1
              echo "wait:$?"
            )
          }
          ! inner b
          echo "fn:$?:$x"
        }
        outer "$x" b
        x+=a
      done
    done
  ;&
  b*|*a) echo "also:$?:$x" ;;&
  *) echo "other:$x" ;;
esac
