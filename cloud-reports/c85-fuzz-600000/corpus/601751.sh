x=a
v=$(
  for ((i=1;i<=3;i++)); do
    if (( i > 1 )); then break; fi
    case "$x" in
      a|b?)
        outer() {
          local x=$1
          inner() {
            local v=$x
            {
              read -r v
              x+=z
              printf '%s\0' "16:$x:$i:$j" >&2
              echo "err:$x" >&2
            } 3>&1 >out 2>&3 <<<"in-$x"
            echo "fd:$?"
            cat out
          }
          ! inner "$@"
          echo "fn:$?:$x"
        }
        outer a b
      ;&
      b*|*a) echo "also:$?:$x" ;&
      *) echo "other:$x" ;;
    esac
    echo "iter:$?:$i"
  done
)
echo "sub:$?:$v"
exit "$?"
