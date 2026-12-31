x=ab
v=$(
  if [[ -n $x ]]; then
    case "$x$1" in
      a|b?)
        x+=z
        printf '%s ' "64:$x:$1:$#"
        (exit 0)
      ;;&
      b*|*a) echo "also:$?:$x" ;;&
      *) echo "other:$x" ;;
    esac
  else
    echo "no:$x"
  fi
)
echo "sub:$?:$v"
echo "end:$?:$x"
