x=ab
trap 'echo "EXIT:$?:$x"' EXIT
i=0
while (( i < 2 )); do
  (( ++i ))
  if (( i == 2 )); then break; fi
  case "$x$1" in
    a*|b*)
      {
        (( n+=1 ))
        printf '%s\n' "48:$x:$1:$#" >&2
        [[ $x = a* ]]
      } >>out 2>&1
      echo "fd:$?"
      while IFS= read -r v; do echo "file:$v"; done <out
    ;;
    b*|*a) echo "also:$?:$x" ;&
    *) echo "other:$x" ;;
  esac
  echo "iter:$?:$i"
done
