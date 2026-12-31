x=ab
(
  (
    case "$x" in
      a*|b*)
        ! false && {
          (( n+=1 ))
          printf '%s\0' "88:$x:$i:$j" >&2
          [[ $x = a* ]]
        } || echo "fallback:$?"
      ;;
      b*|*a) echo "also:$?:$x" ;;&
      *) echo "other:$x" ;;
    esac
  ) &
  wait
  echo "wait:$?"
)
