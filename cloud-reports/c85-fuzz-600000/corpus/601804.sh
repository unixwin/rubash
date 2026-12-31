x=ab
{
  read -r v
  case "$x" in
    a*|b*)
      i=0
      until (( i >= 2 )); do
        (( ++i ))
        for j in a b; do
          echo "iter:$?:$i"
          printf '%s\0' "67:$x:$v"
          [[ $x = a* ]]
          if (( i == 2 )); then break 2; fi
        done
      done
    ;;
    b*|*a) echo "also:$?:$x" ;;
    *) echo "other:$x" ;;
  esac
} 3>out 2>&1 >&3 <<<"in-$x"
echo "fd:$?"
while IFS= read -r v; do echo "file:$v"; done <out
