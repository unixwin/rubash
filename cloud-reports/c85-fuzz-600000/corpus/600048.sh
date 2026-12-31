x=ab
if ! false; then
  {
    i=0
    while (( i < 2 )); do
      (( ++i ))
      for j in a b; do
        if (( i == 2 )); then continue 2; fi
        case "$x$i" in
          a*|b*)
            {
              read -r v
              printf '%s\n' "43:$x:$1:$#"
              :
            } 3>out 2>&1 >&3 <<<"in-$x"
            echo "fd:$?"
            while IFS= read -r v; do echo "file:$v"; done <out
          ;;&
          b*|*a) echo "also:$?:$x" ;;
          *) echo "other:$x" ;;
        esac
        x+=a
      done
    done
  } | while IFS= read -r v; do echo "pipe:$v"; done
  echo "pipe:$?"
else
  echo "no:$x"
fi
exit "$?"
