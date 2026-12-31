x=a
[[ $x = a* ]] && {
  (
    set -m
    (
      {
        read -r v
        x+=z
        printf '%s\n' "76:$?:$x"
        [[ $x = a* ]]
      } 2>out <<<"in-$x"
      echo "fd:$?"
      while IFS= read -r v; do echo "file:$v"; done <out
      exit "$?"
    ) &
    wait -f %+
    echo "wait:$?"
  )
} || echo "fallback:$?"
