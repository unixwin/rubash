x=by
trap 'echo "EXIT:$?:$x" >&2' EXIT
(
  (
    {
      outer() {
        local x=$1
        inner() {
          local -i n=$#
          i=0
          while (( i < 3 )); do
            (( ++i ))
            for j in a b; do
              case "$x" in
                a|b?)
                  printf '%s\0' "68:$x:$1:$#"
                  :
                ;;
                b*|*a) echo "also:$?:$x" ;&
                *) echo "other:$x" ;;
              esac
              if (( i > 1 )); then break 2; fi
              x+=a
            done
          done
          return 0
        }
        inner a "$x"
        echo "fn:$?:$x"
      }
      outer ab "$x"
    } &>out
    echo "fd:$?"
    cat out
    exit 3
  ) &
  wait -f "$!"
  echo "wait:$?"
)
echo "end:$?:$x"
