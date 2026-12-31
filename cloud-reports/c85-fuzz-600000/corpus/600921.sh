x=b
case "$x" in
  a|b?)
    trap 'echo "RETURN:$?:$x"' RETURN
    ! false && {
      (
        (
          (( n+=1 ))
          printf '%s\n' "33:$x" >&2
          :
          exit 3
        ) &
        wait -f "$!"
        echo "wait:$?"
      )
    } || echo "fallback:$?"
    trap - RETURN
  ;;&
  b*|*a) echo "also:$?:$x" ;&
  *) echo "other:$x" ;;
esac
