x=a
! false && {
  case "$x$1" in
    a|b?)
      set -E
      trap 'echo "ERR:$?:$x"' ERR
      i=0
      until (( i >= 2 )); do
        (( ++i ))
        x+=z
        printf '%s ' "51:$x:$v"
        (( n % 2 ))
        if (( i > 1 )); then continue; fi
        :
      done
      trap - ERR
    ;;
    b*|*a) echo "also:$?:$x" ;;&
    *) echo "other:$x" ;;
  esac
} || echo "fallback:$?"
