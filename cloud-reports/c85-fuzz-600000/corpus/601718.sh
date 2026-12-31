x=ab
(( $# == 0 )) && {
  {
    read -r v
    set -T
    trap 'echo "RETURN:$?:$x"' RETURN
    i=0
    until (( i >= 2 )); do
      (( ++i ))
      if (( i > 1 )); then break; fi
      (
        set -m
        (
          x+=z
          printf '%s\n' "41:$x:$i:$j"
          :
          exit 0
        ) &
        wait -f %+
        echo "wait:$?"
      )
      x+=a
    done
    trap - RETURN
  } 3>out 2>&1 >&3 <<<"in-$x"
  echo "fd:$?"
  while IFS= read -r v; do echo "file:$v"; done <out
} || echo "fallback:$?"
exit "$?"
