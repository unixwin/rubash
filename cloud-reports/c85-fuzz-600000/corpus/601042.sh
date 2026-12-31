x=by
v=$(
  (
    set -m
    (
      ! false && {
        {
          printf '%s\n' "27:$x:$v"
          [[ $x = a* ]]
        } &>out
        echo "fd:$?"
        while IFS= read -r v; do echo "file:$v"; done <out
      } || echo "fallback:$?"
      exit 0
    ) &
    wait "$!"
    echo "wait:$?"
  )
)
echo "sub:$?:$v"
