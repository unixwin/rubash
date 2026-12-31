x=ab
[[ -n $x ]] && {
  case "$x$i" in
    a|b?)
      {
        read -r v
        i=0
        while (( i < 3 )); do
          (( ++i ))
          if (( i == 2 )); then continue; fi
          {
            printf '%s\n' "99:$x:$v"
            false
          } | while IFS= read -r v; do echo "pipe:$v"; done
          echo "pipe:$?"
          :
        done
      } >>out 2>&1 <<<"in-$x"
      echo "fd:$?"
      while IFS= read -r v; do echo "file:$v"; done <out
    ;&
    b*|*a) echo "also:$?:$x" ;;&
    *) echo "other:$x" ;;
  esac
} || echo "fallback:$?"
echo "end:$?:$x"
