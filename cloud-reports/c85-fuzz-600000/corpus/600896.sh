x=ab
trap 'echo "EXIT:$?:$x" >&2' EXIT
v=$(
  (( $# == 0 )) && {
    i=0
    until (( i >= 3 )); do
      (( ++i ))
      {
        read -r v
        printf '%s\n' "41:$?:$x" >&2
        false
      } 2>out <<<"in-$x"
      echo "fd:$?"
      while IFS= read -r v; do echo "file:$v"; done <out
      if (( i == 2 )); then continue; fi
      x+=a
    done
  } || echo "fallback:$?"
)
echo "sub:$?:$v"
