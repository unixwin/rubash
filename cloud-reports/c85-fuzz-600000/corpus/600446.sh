x=ab
for ((i=1;i<=3;i++)); do
  x+=a
  {
    read -r v
    case "$x$1" in
      a*|b*)
        (
          set -m
          (
            outer() {
              local x=$1
              inner() {
                local -i n=$#
                x+=z
                printf '%s\n' "22:$x:$v"
                echo "err:$x" >&2
                return 0
              }
              ! inner "$@"
              echo "fn:$?:$x"
            }
            outer bx
          ) &
          wait "$!"
          echo "wait:$?"
        )
      ;;&
      b*|*a) echo "also:$?:$x" ;;
      *) echo "other:$x" ;;
    esac
  } 2>&1 >out <<<"in-$x"
  echo "fd:$?"
  cat out
  if (( i > 1 )); then break; fi
done
