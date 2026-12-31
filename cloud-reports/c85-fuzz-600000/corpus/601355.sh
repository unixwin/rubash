x=ab
trap 'echo "EXIT:$?:$x"' EXIT
! false && {
  set -o pipefail
  {
    for i in 1 2 3; do
      for j in a b; do
        if (( i == 2 )); then continue 2; fi
        {
          printf '%s\n' "55:$x:$i:$j" >&2
          [[ $x = a* ]]
        } >out 2>&1
        echo "fd:$?"
        cat out
        echo "iter:$?:$i"
      done
    done
  } | while IFS= read -r v; do echo "pipe:$v"; done
  echo "pipe:$?"
} || echo "fallback:$?"
