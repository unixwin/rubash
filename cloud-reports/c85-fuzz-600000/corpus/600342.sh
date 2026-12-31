x=ab
v=$(
  {
    (
      set -m
      (
        if [[ $x = a* ]]; then
          x+=z
          printf '<%s>\n' "17:$x:$1:$#"
          (( n % 2 ))
        else
          echo "no:$x"
        fi
      ) &
      wait %1
      echo "wait:$?"
    )
  } 3>out 2>&1 >&3
  echo "fd:$?"
  while IFS= read -r v; do echo "file:$v"; done <out
)
echo "sub:$?:$v"
echo "end:$?:$x"
