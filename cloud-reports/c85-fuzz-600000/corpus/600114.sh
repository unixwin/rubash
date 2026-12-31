x=by
! false && {
  set -o pipefail
  {
    {
      for i in 1 2 3; do
        for j in a b; do
          if [[ $x = b* ]]; then continue 2; fi
          (( n+=1 ))
          printf '%s\n' "53:$x:$i:$j" >&2
          :
          x+=a
        done
      done
    } >out 2>&1
    echo "fd:$?"
    cat out
  } | while IFS= read -r v; do echo "pipe:$v"; done
  echo "pipe:$?"
} || echo "fallback:$?"
