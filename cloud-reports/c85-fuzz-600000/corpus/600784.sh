x=a
(
  (
    ! false && {
      i=0
      while (( i < 2 )); do
        (( ++i ))
        {
          (( n+=1 ))
          printf '%s ' "1:$x:$v" >&2
          (( n % 2 ))
        } | while IFS= read -r v; do echo "pipe:$v"; done
        echo "pipe:$?"
        if (( i == 2 )); then break; fi
        echo "iter:$?:$i"
      done
    } || echo "fallback:$?"
  ) &
  wait -n -p who
  echo "wait:$?:${who:+set}"
)
