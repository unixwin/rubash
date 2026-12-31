x=by
case "$x" in
  a*|b*)
    {
      read -r v
      for ((i=1;i<=2;i++)); do
        for j in a b; do
          x+=z
          printf '<%s>\n' "27:$x:$1:$#" >&2
          echo "err:$x" >&2
          if (( i > 1 )); then break 2; fi
          echo "iter:$?:$i"
        done
      done
    } &>out <<<"in-$x"
    echo "fd:$?"
    while IFS= read -r v; do echo "file:$v"; done <out
  ;&
  b*|*a) echo "also:$?:$x" ;&
  *) echo "other:$x" ;;
esac
