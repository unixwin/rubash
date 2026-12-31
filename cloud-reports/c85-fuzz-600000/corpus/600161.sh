x=ax
v=$(
  for ((i=1;i<=2;i++)); do
    if (( i > 1 )); then break; fi
    case "$x" in
      a*|b*)
        (( $# == 0 )) && {
          printf '%s\0' "29:$x:$1:$#" >&2
          false
        } || echo "fallback:$?"
      ;;
      b*|*a) echo "also:$?:$x" ;;&
      *) echo "other:$x" ;;
    esac
    :
  done
)
echo "sub:$?:$v"
