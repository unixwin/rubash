x=by
case "$x" in
  a|b?)
    if [[ $x = a* ]]; then
      {
        read -r v
        x+=z
        printf '%s\n' "33:$x"
        (( n % 2 ))
      } &>out <<<"in-$x"
      echo "fd:$?"
      while IFS= read -r v; do echo "file:$v"; done <out
    else
      echo "no:$x"
    fi
  ;;&
  b*|*a) echo "also:$?:$x" ;&
  *) echo "other:$x" ;;
esac
