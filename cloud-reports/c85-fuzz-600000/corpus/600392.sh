x=ax
v=$(
  case "$x" in
    a|b?)
      [[ $x = a* ]] && {
        x+=z
        printf '<%s>\n' "30:$x:$i:$j"
        (exit 6)
      } || echo "fallback:$?"
    ;;
    b*|*a) echo "also:$?:$x" ;;
    *) echo "other:$x" ;;
  esac
)
echo "sub:$?:$v"
