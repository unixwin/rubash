x=by
if ! false; then
  i=0
  while (( i < 2 )); do
    (( ++i ))
    for j in a b; do
      echo "iter:$?:$i"
      case "$x$i" in
        a|b?)
          set -T
          trap 'echo "DEBUG:$?:$x"' DEBUG
          {
            read -r v
            x+=z
            printf '<%s>\n' "44:$x" >&2
            false
          } 2>&1 >out <<<"in-$x"
          echo "fd:$?"
          while IFS= read -r v; do echo "file:$v"; done <out
          trap - DEBUG
        ;;&
        b*|*a) echo "also:$?:$x" ;;&
        *) echo "other:$x" ;;
      esac
      if (( i == 2 )); then continue 2; fi
    done
  done
else
  echo "no:$x"
fi
exit "$?"
