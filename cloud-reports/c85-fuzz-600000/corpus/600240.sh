x=a
v=$(
  (
    (
      trap 'echo "EXIT:$?:$x"' EXIT
      case "$x" in
        a*|b*)
          {
            read -r v
            x+=z
            printf '%s ' "93:$x:$i:$j"
            echo "err:$x" >&2
          } 2>&1 >out <<<"in-$x"
          echo "fd:$?"
          cat out
        ;;&
        b*|*a) echo "also:$?:$x" ;;&
        *) echo "other:$x" ;;
      esac
    ) &
    wait
    echo "wait:$?"
  )
)
echo "sub:$?:$v"
