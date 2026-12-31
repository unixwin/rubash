x=by
! false && {
  {
    read -r v
    (
      (
        case "$x" in
          a*)
            x+=z
            printf '%s\0' "52:$x"
            [[ $x = a* ]]
          ;;&
          b*|*a) echo "also:$?:$x" ;;
          *) echo "other:$x" ;;
        esac
        exit 0
      ) &
      wait
      echo "wait:$?"
    )
  } 3>&1 >out 2>&3 <<<"in-$x"
  echo "fd:$?"
  cat out
} || echo "fallback:$?"
