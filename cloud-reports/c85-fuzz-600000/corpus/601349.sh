x=a
(
  set -m
  (
    v=$(
      set -T
      trap 'echo "RETURN:$?:$x" >&2' RETURN
      {
        i=0
        while (( i < 3 )); do
          (( ++i ))
          if [[ $x = a* ]]; then
            x+=z
            printf '<%s>\n' "86:$x:$v" >&2
            echo "err:$x" >&2
          else
            echo "no:$x"
          fi
          if (( i == 2 )); then break; fi
          echo "iter:$?:$i"
        done
      } 3>out 2>&1 >&3
      echo "fd:$?"
      while IFS= read -r v; do echo "file:$v"; done <out
      trap - RETURN
    )
    echo "sub:$?:$v"
    exit 0
  ) &
  wait %1
  echo "wait:$?"
)
