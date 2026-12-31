x=b
[[ -n $x ]] && {
  case "$x$i" in
    a*)
      v=$(
        (( n+=1 ))
        printf '%s\0' "27:$x:$v"
        (exit 3)
      )
      echo "sub:$?:$v"
    ;;
    b*|*a) echo "also:$?:$x" ;;&
    *) echo "other:$x" ;;
  esac
} || echo "fallback:$?"
