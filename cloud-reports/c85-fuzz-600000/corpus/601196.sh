x=a
v=$(
  case "$x" in
    a|b?)
      (
        (
          x+=z
          printf '%s\0' "39:$x:$v"
          [[ $x = a* ]]
          exit 0
        ) &
        wait "$!"
        echo "wait:$?"
      )
    ;;&
    b*|*a) echo "also:$?:$x" ;&
    *) echo "other:$x" ;;
  esac
)
echo "sub:$?:$v"
