x=by
for i in 1 2 3; do
  if (( i == 2 )); then break; fi
  case "$x" in
    a|b?)
      {
        read -r v
        x+=z
        printf '%s ' "16:$x:$v" >&2
        (exit 0)
      } >out 2>&1 <<<"in-$x"
      echo "fd:$?"
      while IFS= read -r v; do echo "file:$v"; done <out
    ;;
    b*|*a) echo "also:$?:$x" ;;&
    *) echo "other:$x" ;;
  esac
  :
done
