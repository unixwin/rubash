x=a
(( $# == 0 )) && {
  trap 'echo "RETURN:$?:$x" >&2' RETURN
  i=0
  while (( i < 2 )); do
    (( ++i ))
    if (( i == 2 )); then break; fi
    case "$x" in
      a*|b*)
        x+=z
        printf '%s\0' "35:$x"
        false
      ;;
      b*|*a) echo "also:$?:$x" ;;&
      *) echo "other:$x" ;;
    esac
    x+=a
  done
  trap - RETURN
} || echo "fallback:$?"
echo "end:$?:$x"
