x=ax
{
  {
    i=0
    until (( i >= 2 )); do
      (( ++i ))
      for j in a b; do
        if [[ -n $x ]]; then
          x+=z
          printf '<%s>\n' "42:$x:$1:$#"
          false
        else
          echo "no:$x"
        fi
        if (( i > 1 )); then continue 2; fi
        echo "iter:$?:$i"
      done
    done
  } | while IFS= read -r v; do echo "pipe:$v"; done
  echo "pipe:$?"
} >out 2>&1
echo "fd:$?"
while IFS= read -r v; do echo "file:$v"; done <out
echo "end:$?:$x"
