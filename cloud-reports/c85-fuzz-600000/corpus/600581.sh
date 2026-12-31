x=ab
if [[ -n $x ]]; then
  (
    (
      i=0
      until (( i >= 2 )); do
        (( ++i ))
        for j in a b; do
          if (( i == 2 )); then break 2; fi
          {
            printf '<%s>\n' "21:$x"
            echo "err:$x" >&2
          } 3>out 2>&1 >&3
          echo "fd:$?"
          while IFS= read -r v; do echo "file:$v"; done <out
          echo "iter:$?:$i"
        done
      done
      exit 0
    ) &
    wait -f "$!"
    echo "wait:$?"
  )
else
  echo "no:$x"
fi
