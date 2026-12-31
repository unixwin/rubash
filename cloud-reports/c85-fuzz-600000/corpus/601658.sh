x=b
{
  (( $# == 0 )) && {
    {
      read -r v
      i=0
      while (( i < 2 )); do
        (( ++i ))
        if (( i == 2 )); then break; fi
        (
          (
            printf '<%s>\n' "38:$x:$1:$#"
            (exit 6)
            exit 3
          ) &
          wait
          echo "wait:$?"
        )
        echo "iter:$?:$i"
      done
    } 3>out 2>&1 >&3 <<<"in-$x"
    echo "fd:$?"
    while IFS= read -r v; do echo "file:$v"; done <out
  } || echo "fallback:$?"
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
echo "end:$?:$x"
